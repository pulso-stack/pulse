// Where the cards go while the user arranges them. It works like the home screen of Android (the order of
// the attempts is that of Launcher3's ReorderAlgorithm): a card that is moved or made larger pushes the
// others, or they go to the nearest free place, and only when there is no other way they get smaller.
// Different from Android, the cards then grow into what is left empty. Nothing is ever over another card.
//
// Boxes are [left, top, width, height] in pixels of a screen W x H. Every answer starts from `base`, the
// boxes before the gesture, so the others go back when the pointer leaves. No DOM here: app.js draws.
var PulsoArrange = (function () {
  'use strict';

  var GAP = 10, MIN = [90, 40], E = .01;
  var clone = function (set) { var out = {}; Object.keys(set).forEach(function (n) { out[n] = set[n].slice(0, 4); }); return out; };
  var hits = function (a, b, gap) { return a[0] < b[0] + b[2] + gap - E && b[0] < a[0] + a[2] + gap - E && a[1] < b[1] + b[3] + gap - E && b[1] < a[1] + a[3] + gap - E; };
  var touching = function (set, box, except) { return Object.keys(set).filter(function (n) { return n !== except && hits(set[n], box, GAP); }); };
  function clean(set, W, H) {
    var names = Object.keys(set);
    return names.every(function (n, i) {
      var q = set[n];
      return q[0] > -E - .5 && q[1] > -E - .5 && q[0] + q[2] < W + .5 && q[1] + q[3] < H + .5 && names.slice(i + 1).every(function (m) { return !hits(q, set[m], 0); });
    });
  }
  // The same work in four directions: everything is turned so that the push goes to the right.
  function turned(q, dir, W, H) { return dir === 'right' ? q.slice() : dir === 'left' ? [W - q[0] - q[2], q[1], q[2], q[3]] : dir === 'down' ? [q[1], q[0], q[3], q[2]] : [H - q[1] - q[3], q[0], q[3], q[2]]; }
  function back(q, dir, W, H) { return dir === 'right' ? q : dir === 'left' ? [W - q[0] - q[2], q[1], q[2], q[3]] : dir === 'down' ? [q[1], q[0], q[3], q[2]] : [q[1], H - q[0] - q[2], q[3], q[2]]; }
  // Moves the named boxes away from `solid` in one direction. What they meet moves too; with `shrink` a box gives
  // width before it pushes the next one.
  function push(set, names, solid, dir, W, H, shrink) {
    var flat = dir === 'left' || dir === 'right', limit = flat ? W : H, min = flat ? MIN[0] : MIN[1], all = {}, steps = 0;
    Object.keys(set).forEach(function (n) { all[n] = turned(set[n], dir, W, H); });
    var wall = turned(solid, dir, W, H);
    function advance(n, left) {
      var b = all[n], need = left - b[0];
      if (need <= E) return true;
      if (++steps > 300) return false;
      var next = Object.keys(all).filter(function (m) { var c = all[m]; return m !== n && c[0] >= b[0] + b[2] - 1 && c[1] < b[1] + b[3] - E && b[1] < c[1] + c[3] - E; });
      var stop = next.reduce(function (x, m) { return Math.min(x, all[m][0] - GAP); }, limit);
      var go = Math.min(need, Math.max(0, stop - b[0] - b[2])); b[0] += go; need -= go;
      if (need > E && shrink) { go = Math.min(need, Math.max(0, b[2] - min)); b[0] += go; b[2] -= go; need -= go; }
      if (need <= E) return true;
      var over = b[0] + b[2] + need - limit;
      if (over > E && over <= 5 && b[2] - over >= min) { b[2] -= over; } else if (over > E) return false;
      if (!next.every(function (m) { return advance(m, b[0] + b[2] + need + GAP); })) return false;
      b[0] += need;
      return true;
    }
    var order = names.slice().sort(function (a, b) { return all[b][0] - all[a][0]; });
    if (!order.every(function (n) { return advance(n, wall[0] + wall[2] + GAP); })) return null;
    var out = {}; Object.keys(all).forEach(function (n) { out[n] = back(all[n], dir, W, H); });
    return out;
  }
  // The nearest free place for a box of this size.
  function vacancy(set, box, solid, W, H) {
    var xs = [box[0], 0, W - box[2]], ys = [box[1], 0, H - box[3]], best = null, far = Infinity, others = Object.keys(set).map(function (n) { return set[n]; }).concat(solid ? [solid] : []);
    others.forEach(function (o) { xs.push(o[0], o[0] + o[2] + GAP, o[0] - GAP - box[2], o[0] + o[2] - box[2]); ys.push(o[1], o[1] + o[3] + GAP, o[1] - GAP - box[3], o[1] + o[3] - box[3]); });
    xs.forEach(function (x) { if (x < -E || x + box[2] > W + E) return; ys.forEach(function (y) {
      if (y < -E || y + box[3] > H + E) return;
      var d = Math.abs(x - box[0]) + Math.abs(y - box[1]), at = [x, y, box[2], box[3]];
      if (d < far && !others.some(function (o) { return hits(o, at, GAP); })) { far = d; best = at; }
    }); });
    return best;
  }
  function price(base, set) {
    return Object.keys(set).reduce(function (sum, n) {
      var a = base[n], b = set[n], size = Math.abs(a[2] - b[2]) + Math.abs(a[3] - b[3]);
      return sum + Math.abs(a[0] - b[0]) + Math.abs(a[1] - b[1]) + size * .8 + (size > 6 ? 60 : 0);
    }, 0);
  }
  var DIRS = ['left', 'right', 'up', 'down'];
  // All the ways to put `box` there: [{ set, cost, how }]. `others` are the boxes without the one that is moved.
  function ways(others, box, W, H, shrink, hole) {
    var inWay = touching(others, box), list = [];
    var add = function (set, how) { if (set && clean(set, W, H) && !touching(set, box).some(function (n) { return hits(set[n], box, GAP - 1); })) list.push({ set: set, cost: price(others, set), how: how }); };
    if (!inWay.length) { add(clone(others), 'free'); return list; }
    DIRS.forEach(function (dir) { add(push(others, inWay, box, dir, W, H, false), dir); });
    var left = clone(others), moved = clone(others), ok = true;
    inWay.forEach(function (n) { delete left[n]; });
    inWay.slice().sort(function (a, b) { return others[b][2] * others[b][3] - others[a][2] * others[a][3]; }).forEach(function (n) {
      var at = ok && vacancy(left, others[n], box, W, H); if (!at) { ok = false; return; } left[n] = moved[n] = at;
    });
    if (ok) add(moved, 'vacancy');
    if (!shrink || list.length) return list;   // smaller only when there is no other way
    DIRS.forEach(function (dir) { add(push(others, inWay, box, dir, W, H, true), dir + ' smaller'); });
    if (hole && inWay.length === 1) { var swap = clone(others), v = swap[inWay[0]]; swap[inWay[0]] = [hole[0], hole[1], Math.min(v[2], hole[2]), Math.min(v[3], hole[3])]; add(swap, 'swap'); }
    // Each one by its shortest way out.
    var set = clone(others);
    for (var i = 0; i < inWay.length && set; i += 1) {
      var tries = DIRS.map(function (dir) { return push(set, [inWay[i]], box, dir, W, H, true); }).filter(Boolean).sort(function (a, b) { return price(others, a) - price(others, b); });
      set = tries[0] || null;
    }
    add(set, 'each');
    return list;
  }
  // The largest empty rectangle that is worth filling.
  function hole(set, W, H) {
    var xs = [0], ys = [0], names = Object.keys(set), best = null;
    names.forEach(function (n) { var q = set[n]; xs.push(q[0] + q[2] + GAP); ys.push(q[1] + q[3] + GAP); });
    xs.forEach(function (x) { ys.forEach(function (y) {
      if (x > W - 12 || y > H - 12 || names.some(function (n) { var q = set[n]; return q[0] - GAP < x - E && x < q[0] + q[2] + GAP - E && q[1] - GAP < y - E && y < q[1] + q[3] + GAP - E; })) return;
      // To the right as far as it goes for every possible height.
      var rights = names.map(function (n) { return set[n]; }).filter(function (q) { return q[1] + q[3] + GAP > y + E && q[0] + q[2] + GAP > x + E; });
      var bottoms = rights.map(function (q) { return q[1] - GAP; }).filter(function (v) { return v > y + 12; }).concat([H]);
      bottoms.forEach(function (bottom) {
        var right = rights.reduce(function (v, q) { return q[1] - GAP < bottom - E ? Math.min(v, q[0] - GAP) : v; }, W), a = (right - x) * (bottom - y);
        if (right - x > 12 && bottom - y > 12 && (!best || a > best[4])) best = [x, y, right - x, bottom - y, a];
      });
    }); });
    return best;
  }
  // How far one border of a box can go out before it meets another box or the edge of the screen.
  function play(set, n, side, W, H) {
    var q = set[n], most = side === 'left' ? q[0] : side === 'up' ? q[1] : side === 'right' ? W - q[0] - q[2] : H - q[1] - q[3];
    Object.keys(set).forEach(function (m) {
      if (m === n) return;
      var o = set[m], row = o[1] < q[1] + q[3] + GAP - E && q[1] < o[1] + o[3] + GAP - E, column = o[0] < q[0] + q[2] + GAP - E && q[0] < o[0] + o[2] + GAP - E;
      if (side === 'left' && row && o[0] < q[0]) most = Math.min(most, q[0] - o[0] - o[2] - GAP);
      if (side === 'right' && row && o[0] > q[0]) most = Math.min(most, o[0] - GAP - q[0] - q[2]);
      if (side === 'up' && column && o[1] < q[1]) most = Math.min(most, q[1] - o[1] - o[3] - GAP);
      if (side === 'down' && column && o[1] > q[1]) most = Math.min(most, o[1] - GAP - q[1] - q[3]);
    });
    return Math.max(0, most);
  }
  function widen(q, side, by) { if (side === 'left') { q[0] -= by; q[2] += by; } else if (side === 'right') q[2] += by; else if (side === 'up') { q[1] -= by; q[3] += by; } else q[3] += by; }
  // The boxes around an empty place grow into it, little by little and together, so that they share it.
  function grow(from, fixed, sides, W, H) {
    var set = clone(from), names = Object.keys(set).filter(function (n) { return n !== fixed; });
    sides.forEach(function (group) {
      for (var again = true, guard = 0; again && guard < 400; guard += 1) {
        again = false;
        names.forEach(function (n) { group.forEach(function (side) { var by = Math.min(6, play(set, n, side, W, H)); if (by > E) { widen(set[n], side, by); again = true; } }); });
      }
    });
    return set;
  }
  var ORDERS = [[['left', 'right'], ['up', 'down']], [['up', 'down'], ['left', 'right']], [['left'], ['up'], ['right'], ['down']], [['up'], ['left'], ['down'], ['right']], [['right'], ['down'], ['left'], ['up']], [['down'], ['right'], ['up'], ['left']]];
  var empty = function (set, W, H) { return 1 - Object.keys(set).reduce(function (a, n) { return a + (set[n][2] + GAP) * (set[n][3] + GAP); }, 0) / ((W + GAP) * (H + GAP)); };
  function fill(from, fixed, W, H, last) {
    if (!hole(from, W, H)) return { set: grow(from, fixed, ORDERS[0], W, H), order: last };
    var best = null, change = function (set) { return Object.keys(set).reduce(function (a, n) { var q = set[n], o = from[n], w = (q[2] - o[2]) / W, h = (q[3] - o[3]) / H, x = (q[0] + q[2] / 2 - o[0] - o[2] / 2) / W, y = (q[1] + q[3] / 2 - o[1] - o[3] / 2) / H; return a + w * w + h * h + x * x + y * y; }, 0); };
    ORDERS.forEach(function (sides, i) {
      var set = grow(from, fixed, sides, W, H), cost = empty(set, W, H) * 40 + change(set) - (i === last ? .05 : 0);
      if (!best || cost < best.cost) best = { set: set, cost: cost, order: i };
    });
    // An empty place that no box can take as a whole: one goes in and its neighbour gives the rest.
    for (var tries = 0, gap; tries < 9 && (gap = hole(best.set, W, H)); tries += 1) {
      var now = empty(best.set, W, H), better = null;
      var consider = function (set) {
        if (!set || !clean(set, W, H)) return;
        for (var k in set) if (set[k][2] < MIN[0] - E || set[k][3] < MIN[1] - E) return;
        ORDERS.slice(0, 2).forEach(function (order) { var full = grow(set, fixed, order, W, H), left = empty(full, W, H), cost = left * 40 + change(full); if (left < now - .002 && (!better || cost < better.cost)) better = { set: full, cost: cost }; });
      };
      Object.keys(best.set).forEach(function (n) {
        if (n === fixed) return;
        ['left', 'right', 'up', 'down'].forEach(function (side) {
          var q = best.set[n].slice(), by = side === 'left' ? q[0] - gap[0] : side === 'right' ? gap[0] + gap[2] - q[0] - q[2] : side === 'up' ? q[1] - gap[1] : gap[1] + gap[3] - q[1] - q[3];
          var faces = side === 'left' || side === 'right' ? q[1] < gap[1] + gap[3] && gap[1] < q[1] + q[3] : q[0] < gap[0] + gap[2] && gap[0] < q[0] + q[2];
          if (!faces || by <= E || by > (side === 'left' || side === 'right' ? gap[2] : gap[3]) + GAP + 1) return;
          // The box keeps only the part that faces the empty place; the others take what it leaves.
          var flat = side === 'left' || side === 'right', p = flat ? 1 : 0, part = q.slice(), low = Math.max(q[p], gap[p]), high = Math.min(q[p] + q[p + 2], gap[p] + gap[p + 2]);
          if (high - low < q[p + 2] - 1 && high - low >= MIN[p] - E) {
            part[p] = low; part[p + 2] = high - low; widen(part, side, by);
            var around = clone(best.set); delete around[n];
            if (!touching(around, part).length) { around[n] = part; consider(around); }
          }
          widen(q, side, by);
          var others = clone(best.set); delete others[n];
          var inWay = touching(others, q); if (fixed && inWay.indexOf(fixed) >= 0) return;
          (side === 'left' || side === 'right' ? ['up', 'down'] : ['left', 'right']).forEach(function (dir) {
            var set = push(others, inWay, q, dir, W, H, true);
            if (!set || fixed && set[fixed].some(function (v, i) { return Math.abs(v - best.set[fixed][i]) > E; })) return;
            set[n] = q; consider(set);
          });
        });
      });
      if (!better) break;
      best.set = better.set;
    }
    return best;
  }
  // An answer with the empty places filled. A box whose size the user is changing keeps the size they give it.
  function filled(answer, name, fixed, W, H, last) {
    if (!answer) return answer;
    var set = clone(answer.set); set[name] = answer.box.slice(0, 4);
    var done = fill(set, fixed ? name : null, W, H, last && last.order), others = done.set;
    answer.box = others[name]; delete others[name]; answer.set = others; answer.order = done.order;
    return answer;
  }
  // When the user lets go after a change of size: what is still empty is between the box and the edge of the
  // screen. The box slides there with the size it has, and the others fill what it leaves; or else it grows.
  function finish(answer, name, W, H) {
    var set = clone(answer.set); set[name] = answer.box.slice(0, 4);
    if (!hole(set, W, H)) return answer;
    var list = [], add = function (boxes, fixed, extra) { var done = fill(boxes, fixed, W, H); list.push({ set: done.set, cost: empty(done.set, W, H) * 40 + extra }); };
    add(set, name, 0);
    ['left', 'right', 'up', 'down'].forEach(function (side) {
      var by = play(set, name, side, W, H); if (by < 1) return;
      var slid = clone(set); slid[name][side === 'left' || side === 'right' ? 0 : 1] += side === 'left' || side === 'up' ? -by : by;
      add(slid, name, .05);
    });
    add(set, null, .15);
    list.sort(function (a, b) { return a.cost - b.cost; });
    var others = list[0].set, box = others[name]; delete others[name];
    return { box: box, set: others, key: answer.key, order: answer.order };
  }
  function without(base, name) { var out = clone(base); delete out[name]; return out; }
  // Moving: `box` is where the pointer holds it. Returns { box, set, how }; `last` is the previous answer, kept when it is about as good.
  function move(base, name, box, W, H, last) {
    var all = [], others = without(base, name), home = base[name], places = [{ box: box, shrink: false, key: 'here' }], best = null;
    touching(others, box).forEach(function (n) {
      var q = others[n];
      [[q[0], q[1]], [q[0] + q[2] - box[2], q[1]], [q[0], q[1] + q[3] - box[3]], [q[0] + q[2] - box[2], q[1] + q[3] - box[3]]].forEach(function (p, i) {
        places.push({ box: [Math.max(0, Math.min(W - box[2], p[0])), Math.max(0, Math.min(H - box[3], p[1])), box[2], box[3]], shrink: true, key: n + i });
      });
    });
    if (home) places.push({ box: home.slice(0, 4), shrink: false, key: 'home' });
    places.forEach(function (place) {
      var away = (Math.abs(place.box[0] - box[0]) + Math.abs(place.box[1] - box[1])) * 4;
      ways(others, place.box, W, H, place.shrink, home).forEach(function (way) {
        var key = place.key + ' ' + way.how, cost = away + way.cost - (last && last.key === key ? 40 : 0);
        all.push({ box: place.box, set: way.set, cost: cost, key: key, small: / smaller|swap|each/.test(way.how) });
      });
    });
    all.sort(function (a, b) { return a.cost - b.cost; });
    best = all[0] || null;
    // A place about as near to the pointer where nothing gets smaller is better.
    var off = function (a) { return Math.abs(a.box[0] - box[0]) + Math.abs(a.box[1] - box[1]); };
    if (best && best.small) best = all.filter(function (a) { return !a.small && !/^home/.test(a.key) && off(a) < off(best) + 30; })[0] || best;
    return best;
  }
  // Changing the size: the others keep to their side of the box. When they cannot give more, the border stops.
  function resize(base, name, box, W, H) {
    var others = without(base, name), from = base[name];
    function room(to) {
      var set = clone(others), i, guard = 0, inWay;
      while ((inWay = touching(set, to)).length) {
        if (++guard > 24) return null;
        var n = inWay[0], b = others[n], dirs = [];
        if (b[0] >= from[0] + from[2] - 1) dirs.push(['right', to[0] + to[2] + GAP - set[n][0]]);
        if (b[0] + b[2] <= from[0] + 1) dirs.push(['left', set[n][0] + set[n][2] + GAP - to[0]]);
        if (b[1] >= from[1] + from[3] - 1) dirs.push(['down', to[1] + to[3] + GAP - set[n][1]]);
        if (b[1] + b[3] <= from[1] + 1) dirs.push(['up', set[n][1] + set[n][3] + GAP - to[1]]);
        dirs.sort(function (p, q) { return p[1] - q[1]; });
        for (i = 0; i < dirs.length; i += 1) { var next = push(set, [n], to, dirs[i][0], W, H, true); if (next && clean(next, W, H)) { set = next; break; } }
        if (i === dirs.length) return null;
      }
      return clean(set, W, H) ? set : null;
    }
    var set = room(box);
    if (set) return { box: box, set: set, key: 'size' };
    var mix = function (tx, ty) { var r = from[0] + from[2], b = from[1] + from[3], x = from[0] + (box[0] - from[0]) * tx, y = from[1] + (box[1] - from[1]) * ty; return [x, y, r + (box[0] + box[2] - r) * tx - x, b + (box[1] + box[3] - b) * ty - y]; };
    var most = function (at) { var low = 0, high = 1; if (room(at(1))) return 1; for (var i = 0; i < 9; i += 1) { var t = (low + high) / 2; if (room(at(t))) low = t; else high = t; } return low; };
    var tx = most(function (t) { return mix(t, 0); }), ty = most(function (t) { return mix(tx, t); }), to = mix(tx, ty);
    set = room(to);
    return set ? { box: to, set: set, key: 'size' } : { box: from.slice(0, 4), set: others, key: 'size' };
  }
  // A step with the keys: what is in the way is pushed on.
  function step(base, name, box, dir, W, H) {
    var others = without(base, name), inWay = touching(others, box);
    var set = inWay.length ? push(others, inWay, box, dir, W, H, true) : others;
    return set && clean(set, W, H) && !Object.keys(set).some(function (n) { return hits(set[n], box, 0); }) ? { box: box, set: set } : null;
  }
  // A card that comes back: its old box when it can be made free, or the nearest place, smaller if it has to be.
  function enter(others, box, W, H) {
    var list = ways(others, box, W, H, true).sort(function (a, b) { return a.cost - b.cost; });
    if (list.length) return { box: box, set: list[0].set };
    for (var k = 1; k > .2; k *= .85) { var at = vacancy(others, [box[0], box[1], Math.max(MIN[0], box[2] * k), Math.max(MIN[1], box[3] * k)], null, W, H); if (at) return { box: at, set: clone(others) }; }
    return null;
  }
  // Boxes that are over each other (from an older version) are taken apart, the largest first.
  function tidy(set, W, H) {
    if (clean(set, W, H)) return set;
    var out = {};
    Object.keys(set).sort(function (a, b) { return set[b][2] * set[b][3] - set[a][2] * set[a][3]; }).forEach(function (n) {
      var q = set[n].slice(0, 4); q[2] = Math.min(W, Math.max(MIN[0], q[2])); q[3] = Math.min(H, Math.max(MIN[1], q[3])); q[0] = Math.max(0, Math.min(W - q[2], q[0])); q[1] = Math.max(0, Math.min(H - q[3], q[1]));
      var answer = enter(out, q, W, H);
      if (answer) { out = answer.set; out[n] = answer.box; }
    });
    return out;
  }
  // The arrangement the page makes by itself (layout() in index.html), close enough to start from: the first
  // change gives every card a box, and nothing should jump. tests/ci/box-editor.sh compares the two.
  var METRICS = ['cpu', 'ram', 'gpu', 'net', 'processes', 'disks', 'weather'];
  // `order`: the cards that are on. `original`: the user never changed the order of the list.
  function automatic(order, shapes, original, W, H) {
    var metrics = order.filter(function (n) { return METRICS.indexOf(n) >= 0; }), count = metrics.length, out = {};
    return W > H ? lying() : upright();

    function row(cards, x, y, w, h, columns) {
      var unit = (w - (columns - 1) * GAP) / columns;
      cards.forEach(function (n, i) { var left = x + i * (unit + GAP); out[n] = [left, y, i === cards.length - 1 ? x + w - left : unit, h]; });
    }
    function upright() {
      var lines = [], open = null, last = metrics[count - 1];
      order.forEach(function (n) {
        if (METRICS.indexOf(n) < 0) { open = null; lines.push({ cards: [n], h: n === 'ai' ? 142 : order.indexOf('ai') >= 0 ? 180 : 204 }); }
        else if (count < 4 || (n === 'disks' && count < 6 && (!open || n === last))) { open = null; lines.push({ cards: [n] }); }
        else if (open) { open.cards.push(n); open = null; }
        else { open = { cards: [n] }; lines.push(open); }
      });
      stack(lines, 0, W);
      return out;
    }
    // Lines from top to bottom: some as high as their text, the others share the rest.
    function stack(lines, x, w) {
      var free = lines.filter(function (line) { return !line.h; }), rest = H - (lines.length - 1) * GAP, y = 0;
      if (!free.length) { delete (lines.filter(function (line) { return line.cards[0] === 'clock'; })[0] || lines[0]).h; stack(lines, x, w); return; }
      lines.forEach(function (line) { rest -= line.h || 0; });
      lines.forEach(function (line) {
        var h = line.h || rest / free.length;
        line.top = y;
        if (line.edge) { row(line.cards, 0, y, W, h, 1); } else { row(line.cards, x, y, w, h, line.columns || line.cards.length); }
        y += h + GAP;
      });
    }
    function lying() {
      var tall = count ? order.filter(function (n) { return shapes[n] === 'tall'; }) : [];
      var list = original && order.indexOf('ai') >= 0 ? order.filter(function (n) { return n !== 'ai'; }).concat('ai') : order, bands = [];
      list.forEach(function (n) {
        var open = bands[bands.length - 1];
        if (tall.indexOf(n) >= 0) return;
        if (METRICS.indexOf(n) < 0) bands.push(n); else if (Array.isArray(open)) open.push(n); else bands.push([n]);
      });
      var groups = bands.filter(Array.isArray).length, room = tall.length ? 3 : count > 6 ? 4 : 5, most = 1, lines = [];
      bands.forEach(function (band, b) {
        if (!Array.isArray(band)) { lines.push({ cards: [band], h: band === 'ai' ? 82 : 48, edge: b === 0 || b === bands.length - 1 }); return; }
        var n = band.length, per = groups > 1 ? (n <= room ? n : n === 4 ? 2 : 3) : tall.length > 1 ? Math.min(n, 2) : [0, 1, 2, 3, 2, 3, 3, 4][n];
        most = Math.max(most, per);
        for (var i = 0; i < n; i += per) lines.push({ cards: band.slice(i, i + per), columns: per });
      });
      var right = function (n) { return metrics.filter(function (m) { return order.indexOf(m) < order.indexOf(n); }).length * 2 > count; };
      var share = Math.min(3, most), fixed = tall.indexOf('ai') >= 0 ? W * .29 : 0, unit = (W - fixed - tall.length * GAP) / (share + (tall.indexOf('clock') >= 0 ? 1.2 : 0));
      var x = 0, end = W, width = function (n) { return n === 'ai' ? fixed : unit * 1.2; }, sides = [];
      tall.filter(function (n) { return !right(n); }).forEach(function (n) { sides.push([n, x]); x += width(n) + GAP; });
      tall.filter(right).reverse().forEach(function (n) { end -= width(n); sides.push([n, end]); end -= GAP; });
      stack(lines, x, end - x);
      var first = lines[0], final = lines[lines.length - 1], top = first.edge ? first.h + GAP : 0, bottom = final.edge ? final.top - GAP : H;
      sides.forEach(function (side) { out[side[0]] = [side[1], top, width(side[0]), bottom - top]; });
      return out;
    }
  }
  return {
    automatic: automatic,
    move: function (base, name, box, W, H, last) { return filled(move(base, name, box, W, H, last), name, false, W, H, last); },
    resize: function (base, name, box, W, H, last) { return filled(resize(base, name, box, W, H), name, true, W, H, last); },
    step: function (base, name, box, dir, W, H) { return filled(step(base, name, box, dir, W, H), name, false, W, H); },
    finish: finish,
    enter: function (others, name, box, W, H) { return filled(enter(others, box, W, H), name, false, W, H); },
    tidy: function (set, W, H) { return fill(tidy(set, W, H), null, W, H).set; },
    clean: clean, full: function (set, W, H) { return !hole(set, W, H); }, empty: empty, GAP: GAP, MIN: MIN
  };
}());
