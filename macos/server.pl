#!/usr/bin/perl
#
# server.pl - Pulso dashboard server (macOS; same API as server.ps1 on Windows)
#
# What it does:
#   - Serves HTTP ONLY on 127.0.0.1 (localhost). No sudo needed.
#   - GET /           -> index.html (from the parent folder)
#   - GET /api/stats  -> JSON with the Mac metrics
#   - Anything else   -> 404 / 405. There is no endpoint that runs commands.
#   - Only accepts the "Host: localhost" header (protects against malicious sites / DNS rebinding).
#
# How it collects (only tools that ship with macOS, no sudo):
#   - A child process runs "top" continuously (one sample per second) and, on every sample,
#     also reads netstat, vm_stat, sysctl, df and ioreg. It sends the finished JSON to the
#     main process through a pipe. HTTP requests only return the latest JSON.
#   - There is no built-in tool that gives per-core usage or temperature without sudo:
#     "cores" is empty and "temp" is null.
#
# Usage:
#   perl server.pl                (port 8080)
#   perl server.pl --port 9090
# To stop: Ctrl+C (or stop.sh when it was started by start.sh).

use strict;
use warnings;
use IO::Socket::INET;
use IO::Select;
use JSON::PP;
use File::Basename qw(dirname basename);
use Cwd qw(abs_path);
use Getopt::Long;
use POSIX qw(strftime);
use Time::HiRes qw(time);   # time() with fractions of a second (accurate network rate)

my $port = 8080;
GetOptions('port=i' => \$port) or die "Usage: perl server.pl [--port N]\n";
die "Invalid port: $port (use 1024 to 65535)\n" if $port < 1024 || $port > 65535;

my $script_dir = dirname(abs_path($0));
my $html_path = "$script_dir/../index.html";   # the page is shared with Windows
my $json = JSON::PP->new->canonical;
my $server;   # server socket (opened further down)

# ---------------------------------------------------------------------------
# Collection functions (run in the child process)
# ---------------------------------------------------------------------------

# Runs a command (no shell: separate arguments) and returns its whole output.
sub output_of {
    my @cmd = @_;
    open(my $fh, '-|', @cmd) or return '';
    local $/;
    my $text = <$fh>;
    close($fh);
    return defined $text ? $text : '';
}

sub mac_name {
    my $name = output_of('/usr/sbin/scutil', '--get', 'ComputerName');
    $name =~ s/\s+$//;
    if ($name eq '') { $name = output_of('/bin/hostname'); $name =~ s/\s+$//; }
    return $name;
}

sub gpu_name {
    # Read only once (system_profiler takes ~1 s).
    my $t = output_of('/usr/sbin/system_profiler', 'SPDisplaysDataType');
    return $t =~ /Chipset Model:\s*(.+)/ ? do { my $n = $1; $n =~ s/\s+$//; $n } : undef;
}

# RAM: total from sysctl; used = app memory (anonymous - purgeable) + wired
# + compressed, like "Memory Used" in Activity Monitor.
sub read_ram {
    my $total = output_of('/usr/sbin/sysctl', '-n', 'hw.memsize') + 0;
    my $vm = output_of('/usr/bin/vm_stat');
    my ($page_size) = $vm =~ /page size of (\d+) bytes/;
    $page_size ||= 4096;
    my %p;
    while ($vm =~ /^(Pages [^:]+):\s+(\d+)\./mg) { $p{$1} = $2; }
    my $apps = ($p{'Anonymous pages'} || 0) - ($p{'Pages purgeable'} || 0);
    $apps = $p{'Pages active'} || 0 unless exists $p{'Anonymous pages'};   # old macOS
    my $used = ($apps + ($p{'Pages wired down'} || 0)
              + ($p{'Pages occupied by compressor'} || 0)) * $page_size;
    return ($used, $total);
}

# Network: sum of the bytes of the "en" interfaces (Wi-Fi and Ethernet). Cumulative counters.
sub read_net_bytes {
    my ($bytes_in, $bytes_out) = (0, 0);
    for my $line (split /\n/, output_of('/usr/sbin/netstat', '-ib')) {
        next unless $line =~ /^(en\d+)\*?\s/ && $line =~ /<Link#/;
        my @c = split /\s+/, $line;
        # Count from the end, because the "Address" column is sometimes empty:
        # ... Ibytes Opkts Oerrs Obytes Coll
        next if @c < 6 || $c[-5] !~ /^\d+$/ || $c[-2] !~ /^\d+$/;
        $bytes_in  += $c[-5];
        $bytes_out += $c[-2];
    }
    return ($bytes_in, $bytes_out);
}

# Disks: the internal data volume (/System/Volumes/Data, or "/" on old macOS)
# and the external volumes in /Volumes.
sub read_disks {
    my @disks;
    my $has_data_volume = -d '/System/Volumes/Data';
    for my $line (split /\n/, output_of('/bin/df', '-kPl')) {
        next unless $line =~ /^\S+\s+(\d+)\s+(\d+)\s+(\d+)\s+\d+%\s+(.+)$/;
        my ($blocks, $free_blocks, $mount) = ($1, $3, $4);
        next unless $blocks > 0;
        my $name;
        if    ($mount eq '/System/Volumes/Data')        { $name = 'Macintosh HD'; }
        elsif ($mount eq '/' && !$has_data_volume)      { $name = 'Macintosh HD'; }
        elsif ($mount =~ m{^/Volumes/([^.].*)$})        { $name = $1; }   # skips hidden volumes (.timemachine...)
        else  { next; }
        my $total = $blocks * 1024;
        my $free = $free_blocks * 1024;
        push @disks, {
            name  => $name,
            label => '',
            total => $total + 0,
            free  => $free + 0,
            usage => sprintf('%.1f', 100 * (1 - $free / $total)) + 0,
        };
    }
    return \@disks;
}

# GPU: ioreg shows "Device Utilization %" and the memory in use, without sudo.
sub read_gpu {
    my $t = output_of('/usr/sbin/ioreg', '-r', '-d', '1', '-w', '0', '-c', 'IOAccelerator');
    my ($usage) = $t =~ /"Device Utilization %"=(\d+)/;
    my ($mem) = $t =~ /"In use system memory"=(\d+)/;
    ($mem) = $t =~ /"vramUsedBytes"=(\d+)/ unless defined $mem;
    return (defined $usage ? $usage + 0 : undef, defined $mem ? $mem + 0 : undef);
}

sub read_uptime {
    my $t = output_of('/usr/sbin/sysctl', '-n', 'kern.boottime');
    return $t =~ /sec = (\d+)/ ? time() - $1 : undef;
}

# Child process loop: one "top" sample per second -> one JSON per line on the pipe.
sub collect {
    my ($writer) = @_;
    my $host = mac_name();
    my $gpu_name = gpu_name();
    my ($prev_in, $prev_out, $prev_time);
    my $disks = [];
    my $cycle = 0;
    my ($gpu_usage, $gpu_mem);

    # -l 0 = forever; -s 1 = every 1 s; -n 0 = no process list (summary only).
    open(my $top, '-|', '/usr/bin/top', '-l', '0', '-s', '1', '-n', '0') or die "could not run top: $!";
    while (my $line = <$top>) {
        next unless $line =~ /^CPU usage:.*?([\d.]+)% idle/;
        my $cpu = sprintf('%.1f', 100 - $1) + 0;
        exit 0 if getppid() == 1;   # the main process died: exit too

        my ($ram_used, $ram_total) = read_ram();

        my ($in, $out) = read_net_bytes();
        my $now = time();
        my ($down, $up) = (0, 0);
        if (defined $prev_time && $now > $prev_time) {
            my $sec = $now - $prev_time;
            $down = $in  >= $prev_in  ? int(($in  - $prev_in)  / $sec) : 0;
            $up   = $out >= $prev_out ? int(($out - $prev_out) / $sec) : 0;
        }
        ($prev_in, $prev_out, $prev_time) = ($in, $out, $now);

        $disks = read_disks() if $cycle % 10 == 0;
        ($gpu_usage, $gpu_mem) = read_gpu() if $cycle % 2 == 0;
        $cycle++;

        my $gpu;
        if (defined $gpu_usage || defined $gpu_mem) {
            $gpu = { name => $gpu_name, usage => $gpu_usage, temp => undef, memUsed => $gpu_mem, memTotal => undef };
        }

        my $data = {
            ready  => JSON::PP::true,
            time   => strftime('%Y-%m-%dT%H:%M:%S', localtime),
            host   => $host,
            uptime => read_uptime(),
            cpu    => { total => $cpu, cores => [] },
            ram    => { used => $ram_used + 0, total => $ram_total + 0 },
            disks  => $disks,
            net    => { down => $down, up => $up },
            gpu    => $gpu,
            error  => undef,
        };
        print {$writer} $json->encode($data), "\n";
    }
    exit 0;
}

# Starts the collector child process. Returns (pid, read end of the pipe).
sub start_collector {
    pipe(my $reader, my $writer) or die "pipe: $!";
    my $pid = fork();
    die "fork: $!" unless defined $pid;
    if ($pid == 0) {
        close($reader);
        close($server) if $server;                # the child must not hold the port
        $SIG{INT} = $SIG{TERM} = 'DEFAULT';       # nor inherit the parent's shutdown()
        $writer->autoflush(1);
        $SIG{PIPE} = sub { exit 0 };
        collect($writer);
    }
    close($writer);
    return ($pid, $reader);
}

# ---------------------------------------------------------------------------
# HTTP server (main process)
# ---------------------------------------------------------------------------
$server = IO::Socket::INET->new(
    LocalAddr => '127.0.0.1',   # localhost only: nothing is reachable from the network
    LocalPort => $port,
    Proto     => 'tcp',
    Listen    => 16,
    ReuseAddr => 1,
) or die "ERROR: could not open port $port. Another program may be using it. ($!)\n";

my ($collector_pid, $collector_pipe) = start_collector();
my $latest_json = '{"ready":false}';
my $buffer = '';

sub shutdown_server {
    kill 'TERM', $collector_pid if $collector_pid;
    close($server) if $server;
    print "Pulso: stopped.\n";
    exit 0;
}
$SIG{INT} = $SIG{TERM} = \&shutdown_server;
$SIG{PIPE} = 'IGNORE';   # the client closed the connection midway: just ignore it
$SIG{CHLD} = 'DEFAULT';

print "Pulso: server at http://localhost:$port/  (Ctrl+C to stop)\n";

sub send_response {
    my ($client, $status, $type, $body, $head_only, $extra) = @_;
    my %reason = (200 => 'OK', 400 => 'Bad Request', 404 => 'Not Found', 405 => 'Method Not Allowed');
    my $header = "HTTP/1.1 $status $reason{$status}\r\n"
               . "Content-Type: $type\r\n"
               . "Content-Length: " . length($body) . "\r\n"
               . "Cache-Control: no-store\r\n"
               . "X-Content-Type-Options: nosniff\r\n"
               . "Referrer-Policy: no-referrer\r\n"
               . ($extra || '')
               . "Connection: close\r\n\r\n";
    print {$client} $header;
    print {$client} $body unless $head_only;
}

sub handle_client {
    my ($client) = @_;
    # Reads the request header, limited to 0.5 s and 8 KB, so a slow client or an idle
    # connection cannot hold up the server.
    my $request = '';
    my $sel = IO::Select->new($client);
    my $deadline = time() + 0.5;
    while ($request !~ /\r?\n\r?\n/ && length($request) < 8192) {
        my $remaining = $deadline - time();
        last if $remaining <= 0 || !$sel->can_read($remaining);
        my $n = sysread($client, my $chunk, 4096);
        last unless $n;
        $request .= $chunk;
    }
    my ($method, $path) = $request =~ /^(\S+)\s+(\S+)\s+HTTP\/\d/;
    return unless defined $method;
    my ($host) = $request =~ /^Host:\s*(\S+)/mi;
    $path =~ s/\?.*$//;

    if (!defined $host || $host !~ /^localhost(:\d+)?$/i) {
        send_response($client, 400, 'text/plain; charset=utf-8', 'Invalid host');
    } elsif ($method ne 'GET' && $method ne 'HEAD') {
        send_response($client, 405, 'text/plain; charset=utf-8', 'Method not allowed', 0, "Allow: GET, HEAD\r\n");
    } elsif ($path eq '/api/stats') {
        send_response($client, 200, 'application/json; charset=utf-8', $latest_json, $method eq 'HEAD');
    } elsif ($path eq '/' || $path eq '/index.html') {
        # Read on every request: the HTML can be edited without restarting.
        if (open(my $fh, '<:raw', $html_path)) {
            local $/; my $html = <$fh>; close($fh);
            send_response($client, 200, 'text/html; charset=utf-8', $html, $method eq 'HEAD');
        } else {
            send_response($client, 404, 'text/plain; charset=utf-8', 'index.html not found');
        }
    } else {
        send_response($client, 404, 'text/plain; charset=utf-8', 'Not found');
    }
}

my $sel = IO::Select->new($server, $collector_pipe);
while (1) {
    for my $handle ($sel->can_read(1)) {
        if ($handle == $server) {
            my $client = $server->accept or next;
            binmode($client);
            eval { handle_client($client) };
            close($client);
        } else {
            # New JSON from the collector (it may arrive in pieces: keep it until the line is complete).
            my $n = sysread($collector_pipe, my $chunk, 65536);
            if (!$n) {
                # The collector died: wait 1 s and start it again.
                $sel->remove($collector_pipe);
                close($collector_pipe);
                waitpid($collector_pid, 0);
                $latest_json = '{"ready":false,"error":"collector restarting"}';
                sleep 1;
                ($collector_pid, $collector_pipe) = start_collector();
                $sel->add($collector_pipe);
                $buffer = '';
                next;
            }
            $buffer .= $chunk;
            while ($buffer =~ s/^([^\n]*)\n//) { $latest_json = $1 if length $1; }
        }
    }
}
