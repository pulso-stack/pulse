# Pre-application questions for SignPath Foundation (draft, to be sent by the owner)

- **To:** `support@signpath.io` (the address SignPath lists for "first interactions or single
  requests" on https://about.signpath.io/support; the Foundation site publishes no separate
  address. Checked 2026-12-07 and again 2026-12-17.)
- **From:** the owner, from the dedicated project address (decided 2026-12-11, created
  2026-12-20), the same one used later in the application form; never a personal address. The
  address is not written in this file. The email is signed with the project identity, not with a
  person's name; question 5 asks how to fill in the First Name and Last Name fields of the form.
- **When:** as soon as `v0.1.0-beta.4` is published (question 3 names it). Before sending, check that the two links
  below open (both opened on 2026-12-17).
- Fill in the one placeholder in the signature, written as **[EMAIL: ...]** (square brackets, so it
  stays visible in GitHub's rendered view). Nothing in the text is personal.
- Question 1 says multi-factor authentication is enabled on the GitHub account: the owner
  confirmed on 2026-12-09 that it is on for `pulso-stack`.
- Question 3 names `v0.1.0-beta.4`. Send the email only after that pre-release is published. It has
  the AI coding tools feature and the WebView2 and DLL loading changes that `CODE_SIGNING.md` and
  `SECURITY.md` describe. If a newer beta is published before the email goes out, name that one.

---

**Subject:** Questions before applying to SignPath Foundation - Pulso (github.com/pulso-stack/pulse)

Hello,

I maintain Pulso, a small MIT-licensed open source project, and I would like to apply for
SignPath Foundation code signing once it qualifies. Before I apply I have five short questions,
so that I prepare the project correctly and do not waste your time with an application that
cannot be accepted.

**The project**

- Repository and home page: https://github.com/pulso-stack/pulse
- Code signing policy: https://github.com/pulso-stack/pulse/blob/main/CODE_SIGNING.md
- License: MIT

Pulso turns an old Android phone into a live hardware monitor for a PC. A small program on the
computer serves one read-only page on localhost (clock, CPU, memory, GPU, network, disks), and
the phone, connected by USB, displays it through `adb reverse`. There is no account, no telemetry
and no cloud service. Pulso is a Rust tray application for non-technical users, built only in
GitHub Actions on GitHub-hosted runners, from tags, with SLSA provenance and an SBOM for each
release. (An older PowerShell script version stays in the repository for developers; it is not
what would be signed.)

One optional feature, off by default, goes beyond hardware values. The page can show whether the
AI coding tools Claude Code and Codex CLI are working, done or waiting for the user, and how much
of their usage limits is used. (The state of Codex sessions is in the source code now and will be
part of the next pre-release; the rest is in `v0.1.0-beta.4`.) Pulso adds its own entries to Claude
Code's settings file only after the user turns the feature on in the Pulso window, and removes them
when the user turns it off or uninstalls Pulso. For Codex it only reads that tool's log files on the
computer, after the user turns that on. The feature makes no network request and keeps nothing from
the conversations. The code signing policy describes it under "Privacy" and "What Pulso changes".

Another optional card, also off by default, lists the names of the five programs that use the most
processor time and memory. Pulso asks Windows for its list of processes and opens none of them.

The code signing policy linked above describes the Rust application, and my questions are about
it.

**Questions**

1. **One-person project.** I am the only maintainer, so I would be author, reviewer and approver
   at the same time. Multi-factor authentication is enabled on the GitHub account and would be on
   SignPath. The code signing policy states this openly. Is a single-maintainer
   project acceptable?

2. **Self-installing single executable.** On Windows the release is one file,
   `Pulso-X.Y.Z-Windows-Setup.exe`. The same executable is the installer, the application and the
   uninstaller: when started outside its install folder it asks for confirmation and copies
   itself to the user's profile (no administrator rights); `--uninstall` removes everything. The
   reason is that every file that runs is then covered by the one signature, and nothing unsigned
   is ever extracted. The artifact configuration would be a zip (the GitHub Actions artifact)
   containing that one PE file, with product name and version enforced. Is this form acceptable?

3. **"Already released in the form that should be signed".** I have published
   `v0.1.0-beta.4` as a public GitHub pre-release: the same single executable, unsigned, built by
   the same workflow from a tag, with SHA-256 sums, an SBOM and a provenance attestation. Does such a pre-release satisfy this condition, so that `v0.1.0` can be the
   first signed release? Or do you need a normal (non-pre-release) unsigned release first?

4. **Runtime download of Android platform-tools.** Pulso needs Google's `adb` to talk to the
   phone. Google's license does not allow redistributing it, so Pulso does not bundle it. If no
   adb is found on the computer, the app asks the user for consent (with a link to Google's
   terms) and then downloads the official platform-tools archive from `dl.google.com`, checks it
   against a SHA-256 value that is fixed in the source code, and keeps it in the user's profile.
   Nothing by Google is in the repository, in the release, or in the file submitted for signing.
   Is this acceptable under the "no proprietary code" condition? This download is the only
   network request made by Pulso's own code, and the policy page says so.

5. **Name in the application.** I maintain Pulso under the project identity `pulso-stack` and keep
   my personal name out of the public project. The application form requires a first name, a last
   name and an email address. Can I apply with the project identity, or do you need my legal name?
   If you need it, who sees it, and is it published anywhere?

I also understand that you look at a project's reputation. Pulso is new; if there is a minimum
you expect before an application makes sense, I would be grateful to know it.

Thank you for running this program for open source projects.

Best regards,
Maintainer of Pulso (pulso-stack) - https://github.com/pulso-stack/pulse
**[EMAIL: contact address]**

---

## Notes for the owner (not part of the email)

- Question 5 was added on 2026-12-20. Their conditions do not mention an email domain or the name of
  the applicant (https://signpath.org/terms, read 2026-12-20), so the project address is enough, and
  the question is only about the name fields of the form.
- Questions 1-4 are the open points of plan section 8 (row S2), section 6.4 and Q5. The last
  paragraph is added because the application form has a required "Reputation" field and both
  2026 first-hand reports found were asked for third-party references
  (`spikes/store/NOTES.md`, part d).
- Their conditions say they "generally don't discuss policy"; the email asks how to comply, it
  does not argue. Keep replies in that tone.
- If the answer to question 3 is "no": publish `v0.1.0-beta.N` again as a normal release, still
  unsigned (already the fallback in the owner decisions of 2026-12-07).
- `CODE_SIGNING.md` already has the Rust-era text (single maintainer, one signed exe, privacy
  section), and `v0.1.0-beta.4` is published as a pre-release, so the email is written in the
  present tense (updated 2026-12-09).
- A former question 5 (where to commit the `github-build-policies` / `github-scm-policies` file)
  was removed: SignPath documents it. A pipeline policy is created in SignPath "with either an
  internal definition, i.e. YAML pasted in the web interface or an external definition stored in
  a source code repository", and is attached per signing policy with level Log or Enforce
  (https://docs.signpath.io/pipeline-policies, read 2026-12-07). No repository path is mandated.
  Who sets it for Foundation projects is not documented; ask only after acceptance, during
  onboarding.
- Question 4 claims one network request for Pulso's **own code** only. A first measurement
  showed the WebView2 runtime contacting Microsoft while the window was open; Pulso now starts
  it with that background traffic switched off. The measurement on a clean machine with a build
  that has this change is still open (issue 8; the Privacy section of `CODE_SIGNING.md` says it
  is planned before `0.1.0`).
- The paragraph about the optional AI coding tools card was added on 2026-12-17: it is the one
  place where Pulso changes a file of another program, so the email says it before SignPath
  finds it. `CODE_SIGNING.md` describes it under Privacy and "What Pulso changes".
- Question 2 matches plan 6.4: the artifact configuration is
  `<zip-file><pe-file .../></zip-file>` because `github-artifact-id` submits a zip.
