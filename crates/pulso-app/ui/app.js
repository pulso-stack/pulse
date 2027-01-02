// The Pulso window. Every text comes from Rust (get_texts / get_state) and is written with
// textContent; elements are built with createElement. The page calls only the four app
// commands; it never talks to the dashboard server.
(function () {
  'use strict';

  var POLL_MS = 500;
  var texts = {};
  var state = null;
  var busy = false;
  var lastHelpPanel = false;
  // The state buttons and checklist rows are rebuilt only when they change: rebuilding them
  // on every poll would drop keyboard focus and lose a click whose mousedown and mouseup land
  // on different elements.
  var lastButtonsKey = null;
  var lastRowsKey = null;
  var probes = { inline: null, dynamic: null, violations: [] };

  function getInvoke() {
    var api = window.__TAURI__;
    if (api && api.core && typeof api.core.invoke === 'function') { return api.core.invoke; }
    var internals = window.__TAURI_INTERNALS__;
    if (internals && typeof internals.invoke === 'function') { return internals.invoke; }
    return null;
  }

  var invoke = getInvoke();

  function byId(id) { return document.getElementById(id); }

  function setText(node, text) {
    if (node) { node.textContent = text === null || text === undefined ? '' : String(text); }
  }

  function t(key) {
    return Object.prototype.hasOwnProperty.call(texts, key) ? texts[key] : '';
  }

  function clear(node) {
    while (node && node.firstChild) { node.removeChild(node.firstChild); }
  }

  function applyTexts() {
    var nodes = document.querySelectorAll('[data-text]');
    for (var i = 0; i < nodes.length; i += 1) {
      setText(nodes[i], t(nodes[i].getAttribute('data-text')));
    }
    document.title = t('title');
    byId('screen-side').setAttribute('aria-label', t('cards.side'));
    byId('weather-side').setAttribute('aria-label', t('weather.side'));
    byId('city-name').setAttribute('aria-label', t('weather.city'));
    byId('city-name').setAttribute('placeholder', t('weather.city'));
    var shapes = document.querySelectorAll('.shape');
    for (var k = 0; k < shapes.length; k += 1) {
      shapes[k].setAttribute('aria-label', t('cards.shape.' + shapes[k].getAttribute('data-card')));
    }
    var rows = cardRows();
    for (var j = 0; j < rows.length; j += 1) {
      var name = t('cards.move') + ' ' + t('cards.' + rows[j].getAttribute('data-card'));
      rows[j].querySelector('.grip').setAttribute('aria-label', name);
    }
  }

  function run(action, value) {
    if (!invoke) { return Promise.resolve(null); }
    var args = { action: action, value: value === undefined ? null : value };
    return invoke('run_action', args).then(function (reply) {
      if (action === 'copy_report' && reply && typeof reply.text === 'string') {
        copyReport(reply.text);
      }
      refresh();
      return reply;
    }, function () {
      refresh();
      return null;
    });
  }

  function copyReport(text) {
    var result = byId('report-result');
    var area = byId('report-text');
    function fallback() {
      area.value = text;
      area.hidden = false;
      area.select();
      setText(result, t('help.copyFailed'));
      result.hidden = false;
    }
    if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
      navigator.clipboard.writeText(text).then(function () {
        area.hidden = true;
        setText(result, t('help.copied'));
        result.hidden = false;
      }, fallback);
    } else {
      fallback();
    }
  }

  // A fixed button of the setup or status view or of the footer whose action the state already
  // offers (Show on phone, Preview on this PC) is hidden, so the window never shows the same
  // button twice. Returns the action of the hidden button that had the keyboard focus.
  function hideRepeatedButtons(buttons) {
    var offered = [];
    for (var i = 0; i < buttons.length; i += 1) { offered.push(buttons[i].action); }
    var focused = null;
    var fixed = document.querySelectorAll(
      '[data-view] button[data-action], .footer button[data-action]');
    for (var j = 0; j < fixed.length; j += 1) {
      var action = fixed[j].getAttribute('data-action');
      fixed[j].hidden = offered.indexOf(action) >= 0;
      if (fixed[j].hidden && document.activeElement === fixed[j]) { focused = action; }
    }
    var rows = document.querySelectorAll('[data-view] .buttons');
    for (var k = 0; k < rows.length; k += 1) {
      rows[k].hidden = rows[k].querySelector('button:not([hidden])') === null;
    }
    return focused;
  }

  function renderButtons(buttons) {
    var box = byId('state-buttons');
    var key = JSON.stringify(buttons);
    if (key === lastButtonsKey) { return; }
    lastButtonsKey = key;
    var focused = hideRepeatedButtons(buttons);
    clear(box);
    for (var i = 0; i < buttons.length; i += 1) {
      var button = document.createElement('button');
      button.type = 'button';
      button.className = i === 0 ? 'primary' : '';
      button.setAttribute('data-action', buttons[i].action);
      if (typeof buttons[i].value === 'string') {
        button.setAttribute('data-value', buttons[i].value);
      }
      setText(button, buttons[i].label);
      box.appendChild(button);
      // The focus moves from a hidden fixed button to the state's button of the same action.
      if (buttons[i].action === focused) { button.focus(); focused = null; }
    }
    box.hidden = buttons.length === 0;
  }

  function renderRows(rows) {
    var list = byId('rows');
    var key = JSON.stringify(rows);
    if (key === lastRowsKey) { return; }
    lastRowsKey = key;
    clear(list);
    for (var i = 0; i < rows.length; i += 1) {
      var item = document.createElement('li');
      item.className = 'row row-' + rows[i].state;
      item.setAttribute('data-row', rows[i].id);
      var mark = document.createElement('span');
      mark.className = 'mark';
      mark.setAttribute('aria-hidden', 'true');
      var label = document.createElement('span');
      label.className = 'label';
      setText(label, rows[i].text);
      item.appendChild(mark);
      item.appendChild(label);
      if (typeof rows[i].detail === 'string') {
        var detail = document.createElement('p');
        detail.className = 'detail';
        setText(detail, rows[i].detail);
        item.appendChild(detail);
      }
      list.appendChild(item);
    }
  }

  function setChecked(action, checked) {
    var input = document.querySelector('input[data-action="' + action + '"]');
    if (input && document.activeElement !== input) { input.checked = !!checked; }
  }

  function phoneText(phone) {
    if (!phone) { return t('value.automatic'); }
    return phone.label + ' (' + phone.tail + ')';
  }

  // The "AI coding tools" section: one switch-like pair of buttons, the state and the last
  // problem (a sentence from Rust, written with textContent).
  // `waiting` is 'off', 'on' or 'outdated' (entries of an older Pulso or of another copy of it:
  // the same button then says "Update").
  function aiButton(action) {
    return document.querySelector('#ai-tools button[data-action="' + action + '"]');
  }

  // One Claude Code entry (the hook or the status line). `entries` is what Claude Code's
  // settings hold ('off', 'on' or 'outdated'); `on` is Pulso's own switch. They differ after a
  // failed "Turn off": the switch is off, the entries stay, and the window offers to remove them.
  function renderClaudeEntry(ai, entries, on, stateId, prefix) {
    var key = 'ai.notFound';
    if (ai.found) {
      if (entries === 'outdated') { key = 'ai.outdated'; }
      else if (entries === 'on') { key = on ? 'ai.on' : 'ai.leftover'; }
      else { key = 'ai.off'; }
    }
    setText(byId(stateId), t(key));
    var onButton = aiButton(prefix + '_on');
    var offButton = aiButton(prefix + '_off');
    setText(onButton, t(entries === 'outdated' ? 'ai.update' : 'ai.turnOn'));
    // A running WSL installation can use Linux bash even without Git Bash on Windows.
    var complete = entries === 'on' && on;
    onButton.hidden = !ai.found || complete || !ai.shellOk;
    var hasEntries = entries !== 'off';
    setText(offButton, t(hasEntries && !on ? 'ai.remove' : 'ai.turnOff'));
    offButton.hidden = !hasEntries && !on;
  }

  // Both switches apply to the listed locations that can run Pulso.
  function renderPlaces(places) {
    var line = byId('ai-places');
    var names = [];
    var warnings = [];
    for (var i = 0; i < places.length; i += 1) {
      names.push(places[i].name);
      if (places[i].unavailable) {
        warnings.push(places[i].name + ': ' + places[i].unavailable + '.');
      }
    }
    setText(line, t('ai.places') + ' ' + names.join(', ') + '.');
    line.hidden = !names.length;
    var shell = byId('ai-shell');
    setText(shell, warnings.join(' '));
    shell.hidden = !warnings.length;
  }

  function renderAi(ai) {
    renderPlaces(ai.places);
    renderClaudeEntry(ai, ai.waiting, ai.waitingOn, 'ai-state', 'ai_waiting');
    renderClaudeEntry(ai, ai.usage, ai.usageOn, 'ai-usage-state', 'ai_usage');
    setText(byId('ai-codex-state'), t(ai.codex ? 'ai.on' : 'ai.off'));
    aiButton('ai_codex_on').hidden = ai.codex;
    aiButton('ai_codex_off').hidden = !ai.codex;
    setText(byId('ai-codex-sessions-state'), t(ai.codexSessions ? 'ai.on' : 'ai.off'));
    aiButton('ai_codex_sessions_on').hidden = ai.codexSessions;
    aiButton('ai_codex_sessions_off').hidden = !ai.codexSessions;
    setText(byId('ai-kiro-state'), t(ai.kiro ? 'ai.on' : 'ai.off'));
    aiButton('ai_kiro_on').hidden = ai.kiro;
    aiButton('ai_kiro_off').hidden = !ai.kiro;
    var problem = byId('ai-problem');
    setText(problem, ai.problem);
    problem.hidden = typeof ai.problem !== 'string';
  }

  function renderTheme(theme) {
    var root = document.documentElement;
    if (root.getAttribute('data-theme') === theme) { return; }
    root.setAttribute('data-theme', theme);
    setText(byId('current-theme'), t('themes.' + theme));
    var choices = byId('themes').querySelectorAll('button');
    for (var i = 0; i < choices.length; i += 1) {
      choices[i].setAttribute('aria-pressed', String(choices[i].getAttribute('data-value') === theme));
    }
  }

  function renderShape(card, shape) {
    var choices = document.querySelectorAll('.shape[data-card="' + card + '"] button');
    for (var i = 0; i < choices.length; i += 1) {
      choices[i].setAttribute('aria-pressed', String(choices[i].getAttribute('data-value') === shape));
    }
  }

  // --- The weather ---
  var lastCities = null;   // the buttons are rebuilt only when the cities change
  function renderWeather(settings, weather) {
    var city = settings.city, state = '';
    setChecked('set_weather', settings.on);
    setChecked('set_weather_photo', !settings.plain);
    setText(byId('weather-now'), settings.on && city ? city.name : t('weather.off'));
    // The card has nothing to show until the weather is on.
    setText(list.querySelector('[data-text="cards.weather"]'), t(settings.on && city ? 'cards.weather' : 'cards.weather.off'));
    if (weather.search === 'running') { state = t('weather.searching'); }
    else if (weather.search === 'failed') { state = t('weather.failed'); }
    else if (weather.search === 'found') { state = t(weather.cities.length ? 'weather.pick' : 'weather.none'); }
    else if (settings.on && !city) { state = t('weather.noCity'); }
    else if (weather.failing) { state = t('weather.failing'); }
    else if (city) { state = t('weather.chosen') + ' ' + city.name + (city.region ? ', ' + city.region : '') + '.'; }
    if (byId('city-state').textContent !== state) { setText(byId('city-state'), state); }
    byId('city-state').hidden = !state;
    byId('city-form').querySelector('button').disabled = weather.search === 'running';
    var key = JSON.stringify(weather.cities);
    if (key !== lastCities) {
      lastCities = key;
      clear(byId('city-list'));
      weather.cities.forEach(function (found, index) {
        var button = document.createElement('button');
        button.type = 'button';
        button.setAttribute('data-action', 'pick_city');
        button.setAttribute('data-value', String(index));
        setText(button, found[0] + (found[1] ? ', ' + found[1] : ''));
        byId('city-list').appendChild(button);
      });
      byId('city-list').hidden = !weather.cities.length;
    }
    var sides = byId('weather-side').querySelectorAll('button');
    for (var i = 0; i < sides.length; i += 1) {
      sides[i].setAttribute('aria-pressed', String(sides[i].getAttribute('data-value') === (settings.side || 'date')));
    }
  }
  byId('city-form').addEventListener('submit', function (event) {
    event.preventDefault();
    var text = byId('city-name').value.trim();
    if (text.length > 1) { run('search_city', text); }
  });

  // --- The order of the cards ---
  // A row is moved by moving its neighbours around it, so it keeps the pointer and the focus.
  var list = byId('card-list');
  var drag = null;          // the row that is held: { row, y, before, moved }
  var wantedOrder = null;   // the order of the user, until Rust reports the same one
  var sendingOrder = false;

  function cardRows() { return byId('card-list').querySelectorAll('.card-row'); }

  function shownOrder() {
    var names = [];
    var rows = cardRows();
    for (var i = 0; i < rows.length; i += 1) { names.push(rows[i].getAttribute('data-card')); }
    return names.join();
  }

  function showOrder(order) {
    if (order === shownOrder()) { return; }
    var focused = document.activeElement;
    var names = order.split(',');
    for (var i = 0; i < names.length; i += 1) {
      var row = list.querySelector('.card-row[data-card="' + names[i] + '"]');
      if (row) { list.appendChild(row); }
    }
    if (focused && list.contains(focused)) { focused.focus(); }
  }

  function renderOrder(order) {
    if (order === wantedOrder) { wantedOrder = null; }
    if (drag || wantedOrder !== null) { return; }
    showOrder(order);
    byId('card-reset').hidden = order === byId('card-reset').firstElementChild.getAttribute('data-value');
  }

  // One request at a time, so two quick moves cannot arrive in the wrong order.
  function sendOrder() {
    if (sendingOrder || wantedOrder === null) { return; }
    var order = wantedOrder;
    sendingOrder = true;
    run('set_card_order', order).then(function (reply) {
      sendingOrder = false;
      if (wantedOrder !== order) { sendOrder(); }
      else if (reply === null) { wantedOrder = null; }   // refused: the next state puts it back
    });
  }

  function keepOrder(row) {
    var order = shownOrder();
    var names = order.split(',');
    var name = row.getAttribute('data-card');
    setText(byId('card-moved'), t('cards.' + name) + ': ' + (names.indexOf(name) + 1) + ' / ' + names.length);
    wantedOrder = order;
    sendOrder();
  }

  // Moves the row one place up (-1) or down (1); false at the end of the list.
  function step(row, direction) {
    var other = direction < 0 ? row.previousElementSibling : row.nextElementSibling;
    if (!other) { return false; }
    list.insertBefore(other, direction < 0 ? row.nextElementSibling : row);
    return true;
  }

  function dragTo(pageY) {
    var row = drag.row;
    var moved = true;
    while (moved) {
      var offset = pageY - drag.y;
      var other = offset < 0 ? row.previousElementSibling : row.nextElementSibling;
      moved = !!other && Math.abs(offset) > other.offsetHeight / 2;
      if (moved) {
        drag.y += (offset < 0 ? -1 : 1) * other.offsetHeight;
        step(row, offset < 0 ? -1 : 1);
      }
    }
    // The row follows the pointer, but not out of the list.
    var top = Math.max(-row.offsetTop, Math.min(pageY - drag.y, list.clientHeight - row.offsetTop - row.offsetHeight));
    row.style.transform = 'translateY(' + top + 'px)';
  }

  function endDrag(keep) {
    if (!drag) { return; }
    var held = drag;
    drag = null;
    held.row.classList.remove('dragged');
    held.row.style.transform = '';
    if (!held.moved) { return; }
    // The click that ends a drag must not turn the card on or off.
    var swallow = function (event) { event.preventDefault(); event.stopPropagation(); };
    document.addEventListener('click', swallow, true);
    window.setTimeout(function () { document.removeEventListener('click', swallow, true); }, 0);
    if (!keep) { showOrder(held.before); }
    else if (shownOrder() !== held.before) { keepOrder(held.row); }
  }

  list.addEventListener('pointerdown', function (event) {
    var row = event.target.closest('.card-row');
    // A finger on the text scrolls the window; on the handle it drags.
    var handle = event.target.closest('.grip');
    if (!row || drag || event.button !== 0 || (event.pointerType === 'touch' && !handle)) { return; }
    drag = { row: row, id: event.pointerId, y: event.pageY, before: shownOrder(), moved: false };
  });
  document.addEventListener('pointermove', function (event) {
    if (!drag || event.pointerId !== drag.id) { return; }
    if (!drag.moved) {
      if (Math.abs(event.pageY - drag.y) < 4) { return; }
      drag.moved = true;
      drag.row.classList.add('dragged');
      try { drag.row.setPointerCapture(event.pointerId); } catch (e) { /* the pointer is gone */ }
    }
    if (event.clientY < 24) { window.scrollBy(0, -12); }
    else if (event.clientY > window.innerHeight - 24) { window.scrollBy(0, 12); }
    dragTo(event.clientY + window.scrollY);
  });
  document.addEventListener('pointerup', function (event) {
    if (drag && event.pointerId === drag.id) { endDrag(true); }
  });
  document.addEventListener('pointercancel', function (event) {
    if (drag && event.pointerId === drag.id) { endDrag(false); }
  });
  list.addEventListener('dragstart', function (event) { event.preventDefault(); });
  document.addEventListener('keydown', function (event) {
    if (event.key === 'Escape') { endDrag(false); return; }
    var handle = event.target.closest('.grip');
    var directions = { ArrowUp: -1, Home: -1, ArrowDown: 1, End: 1 };
    if (!handle || drag || !Object.prototype.hasOwnProperty.call(directions, event.key)) { return; }
    event.preventDefault();
    var row = handle.closest('.card-row');
    var moved = step(row, directions[event.key]);
    if (!moved) { return; }
    if (event.key === 'Home' || event.key === 'End') {
      while (moved) { moved = step(row, directions[event.key]); }
    }
    keepOrder(row);
  });

  // --- The cards as boxes ---
  // A small picture of the phone's screen. A card in it is moved and resized like a window; arrange.js says
  // where the others go. Boxes are saved in ten-thousandths of the screen, where neighbours touch, one set for
  // each direction of the phone. A direction without them is arranged by the page, as the list below says.
  var arrange = window.PulsoArrange;
  var SCREENS = { landscape: [871, 391], portrait: [391, 871] };   // a large phone; only the shape matters
  var SNAP = 6, MOVE_WAIT = 110;
  var side = 'landscape';
  var held = null;           // the card that is moved or resized
  var wantedBoxes = null;    // the boxes of the user, until Rust reports the same ones
  var sendingBoxes = false;
  var shownCards = '';

  function copy(value) { return JSON.parse(JSON.stringify(value)); }
  function canonical(boxes) {
    return JSON.stringify(['landscape', 'portrait'].map(function (name) {
      var set = boxes[name] || {};
      return Object.keys(set).sort().map(function (card) { return [card, set[card]]; });
    }));
  }
  function savedBoxes() { return wantedBoxes || state.settings.cardBoxes; }
  function cardsOn() {
    return state.settings.cardOrder.filter(function (name) { return state.settings.cards[name]; });
  }
  // From ten-thousandths to pixels of the screen and back. Borders are rounded, not sizes, so neighbours touch.
  function toPixels(box, screen) {
    var x = (screen[0] + arrange.GAP) / 10000, y = (screen[1] + arrange.GAP) / 10000;
    return [box[0] * x, box[1] * y, box[2] * x - arrange.GAP, box[3] * y - arrange.GAP];
  }
  function toUnits(box, screen) {
    var unit = function (value, size) { return Math.max(0, Math.min(10000, Math.round(value * 10000 / (size + arrange.GAP)))); };
    var left = unit(box[0], screen[0]), top = unit(box[1], screen[1]);
    return [left, top, unit(box[0] + box[2] + arrange.GAP, screen[0]) - left, unit(box[1] + box[3] + arrange.GAP, screen[1]) - top];
  }
  function ownBoxes(name) {
    var set = savedBoxes()[name], cards = cardsOn();
    return !!set && cards.length > 0 && cards.every(function (card) { return !!set[card]; });
  }
  // Every card that is on, in pixels of the screen.
  function boxesOf(name) {
    var screen = SCREENS[name], out = {}, set = savedBoxes()[name];
    if (!ownBoxes(name)) {
      var order = state.settings.cardOrder;
      return arrange.automatic(cardsOn(), { clock: state.settings.clockShape, ai: state.settings.aiShape }, order.join() === ORIGINAL_ORDER, screen[0], screen[1]);
    }
    cardsOn().forEach(function (card) { out[card] = toPixels(set[card], screen); });
    return arrange.clean(out, screen[0], screen[1]) ? out : arrange.tidy(out, screen[0], screen[1]);
  }
  var ORIGINAL_ORDER = byId('card-reset').firstElementChild.getAttribute('data-value');

  // The boxes of one direction with `pixels` in it; the place of a card that is off is kept.
  function withBoxes(boxes, name, pixels) {
    var next = copy(boxes), set = next[name] || {};
    Object.keys(pixels).forEach(function (card) { set[card] = toUnits(pixels[card], SCREENS[name]); });
    next[name] = set;
    return next;
  }
  // One request at a time, as for the order.
  function sendBoxes() {
    if (sendingBoxes || wantedBoxes === null) { return Promise.resolve(); }
    var boxes = wantedBoxes;
    sendingBoxes = true;
    return run('set_card_boxes', JSON.stringify(boxes)).then(function (reply) {
      sendingBoxes = false;
      if (wantedBoxes !== boxes) { return sendBoxes(); }
      if (reply === null) { wantedBoxes = null; }   // refused: the next state puts them back
      return null;
    });
  }
  function keepBoxes(boxes) { wantedBoxes = boxes; drawScreen(); return sendBoxes(); }

  // A card was turned on or off: in a direction with boxes the others make room, or take its place.
  function switchCard(card, on) {
    var boxes = copy(savedBoxes()), changed = false, others = cardsOn().filter(function (name) { return name !== card; });
    Object.keys(SCREENS).forEach(function (name) {
      var screen = SCREENS[name], set = boxes[name], pixels = {};
      if (!set || !others.length || !others.every(function (other) { return set[other]; })) { return; }
      others.forEach(function (other) { pixels[other] = toPixels(set[other], screen); });
      if (on) {
        var place = set[card] ? toPixels(set[card], screen) : [0, 0, screen[0] * 0.3, screen[1] * 0.3];
        var answer = arrange.enter(pixels, card, place, screen[0], screen[1]);
        if (!answer) { return; }
        pixels = answer.set;
        pixels[card] = answer.box;
      } else {
        pixels = arrange.tidy(pixels, screen[0], screen[1]);
      }
      boxes = withBoxes(boxes, name, pixels);
      changed = true;
    });
    var flip = function () { return run('set_card_' + card, on ? 'on' : 'off'); };
    if (!changed) { flip(); return; }
    // The box first when the card comes, so that the phone never shows it without one.
    if (on) { keepBoxes(boxes).then(flip); } else { flip().then(function () { keepBoxes(boxes); }); }
  }

  function screenScale() {
    var screen = SCREENS[side], width = byId('screen-room').clientWidth - 2 * SCREEN_EDGE;
    return Math.min(width / (screen[0] + 2 * arrange.GAP), Math.max(150, window.innerHeight * (side === 'landscape' ? 0.62 : 0.72)) / (screen[1] + 2 * arrange.GAP));
  }
  var SCREEN_EDGE = 3;   // the border of the phone in the picture

  function setBox(node, box, scale) {
    node.style.left = (box[0] + arrange.GAP) * scale + 'px';
    node.style.top = (box[1] + arrange.GAP) * scale + 'px';
    node.style.width = box[2] * scale + 'px';
    node.style.height = box[3] * scale + 'px';
  }
  function boxOf(card) { return byId('screen').querySelector('.box[data-card="' + card + '"]'); }

  function drawScreen() {
    if (!state || !byId('cards').open) { return; }
    var screen = byId('screen'), scale = screenScale(), size = SCREENS[side], cards = cardsOn();
    if (!(scale > 0)) { return; }
    screen.style.width = (size[0] + 2 * arrange.GAP) * scale + 'px';
    screen.style.height = (size[1] + 2 * arrange.GAP) * scale + 'px';
    var key = cards.join();
    if (key !== shownCards) { buildBoxes(cards); shownCards = key; }
    var boxes = held && held.boxes ? held.boxes : boxesOf(side);
    cards.forEach(function (card) { if (boxes[card]) { setBox(boxOf(card), boxes[card], scale); } });
    var landing = byId('screen').querySelector('.landing');
    landing.hidden = !(held && held.landing);
    if (!landing.hidden) { setBox(landing, held.landing, scale); }
    var own = ownBoxes(side);
    byId('screen-auto').hidden = !own;
    byId('cards').classList.toggle('own-boxes', own);
    byId('order-about').hidden = own;
    byId('boxes-about').hidden = !own;
    var choices = byId('screen-side').children;
    for (var i = 0; i < choices.length; i += 1) {
      choices[i].setAttribute('aria-pressed', String(choices[i].getAttribute('data-side') === side));
    }
  }
  function buildBoxes(cards) {
    var screen = byId('screen'), focused = document.activeElement && document.activeElement.getAttribute('data-card');
    var inside = screen.contains(document.activeElement);
    clear(screen);
    var landing = document.createElement('div');
    landing.className = 'landing';
    landing.hidden = true;
    screen.appendChild(landing);
    cards.forEach(function (card) {
      var box = document.createElement('div'), name = document.createElement('span');
      box.className = 'box';
      box.tabIndex = 0;
      box.setAttribute('data-card', card);
      box.setAttribute('role', 'group');
      box.setAttribute('aria-label', t('cards.' + card) + '. ' + t('cards.box.keys'));
      setText(name, t('cards.' + card));
      box.appendChild(name);
      ['nw', 'ne', 'sw', 'se'].forEach(function (corner) {
        var mark = document.createElement('i');
        mark.className = corner;
        box.appendChild(mark);
      });
      screen.appendChild(box);
    });
    if (inside && focused && boxOf(focused)) { boxOf(focused).focus(); }
  }
  function renderBoxes() {
    if (wantedBoxes !== null && !sendingBoxes && canonical(wantedBoxes) === canonical(state.settings.cardBoxes)) { wantedBoxes = null; }
    if (!held) { drawScreen(); }
  }

  // Which part of a card the pointer is on: a border, a corner, or the middle. A border can also be caught
  // from the gap beside it.
  function partAt(event) {
    var scale = screenScale(), frame = byId('screen').getBoundingClientRect(), boxes = boxesOf(side), best = null, far = 5;
    var x = event.clientX - frame.left - SCREEN_EDGE, y = event.clientY - frame.top - SCREEN_EDGE;
    Object.keys(boxes).forEach(function (card) {
      var q = boxes[card], left = (q[0] + arrange.GAP) * scale, top = (q[1] + arrange.GAP) * scale, width = q[2] * scale, height = q[3] * scale;
      var away = Math.max(left - x, x - left - width, top - y, y - top - height, 0);
      if (away > far || (best && away >= best.away)) { return; }
      var mx = Math.min(7, width / 4), my = Math.min(7, height / 4);
      var edge = (y < top + my ? 'n' : y > top + height - my ? 's' : '') + (x < left + mx ? 'w' : x > left + width - mx ? 'e' : '');
      best = { card: card, edge: edge || 'move', away: away };
    });
    return best;
  }
  function showPart(part) {
    var screen = byId('screen'), boxes = screen.querySelectorAll('.box');
    screen.setAttribute('data-part', part ? part.edge : '');
    for (var i = 0; i < boxes.length; i += 1) { boxes[i].classList.toggle('hot', !!part && boxes[i].getAttribute('data-card') === part.card); }
  }
  // The box as the pointer has it, before the others are asked.
  function pulled(from, edge, dx, dy, screen) {
    var left = from[0], top = from[1], right = left + from[2], bottom = top + from[3], least = arrange.MIN;
    if (edge === 'move') {
      return [Math.max(0, Math.min(screen[0] - from[2], left + dx)), Math.max(0, Math.min(screen[1] - from[3], top + dy)), from[2], from[3]];
    }
    if (edge.indexOf('w') >= 0) { left = Math.max(0, Math.min(right - least[0], left + dx)); }
    if (edge.indexOf('e') >= 0) { right = Math.min(screen[0], Math.max(left + least[0], right + dx)); }
    if (edge.indexOf('n') >= 0) { top = Math.max(0, Math.min(bottom - least[1], top + dy)); }
    if (edge.indexOf('s') >= 0) { bottom = Math.min(screen[1], Math.max(top + least[1], bottom + dy)); }
    return [left, top, right - left, bottom - top];
  }
  // Light snapping to the edges of the screen and of the other cards.
  function snapped(box, edge, base, card, screen, scale) {
    var out = box.slice();
    [0, 1].forEach(function (axis) {
      var size = axis + 2, lines = [0, screen[axis]], ends = axis === 0 ? ['w', 'e'] : ['n', 's'], reach = SNAP / scale;
      Object.keys(base).forEach(function (other) {
        if (other === card) { return; }
        var q = base[other];
        lines.push(q[axis], q[axis] + q[size], q[axis] - arrange.GAP, q[axis] + q[size] + arrange.GAP);
      });
      var near = function (value) {
        return lines.reduce(function (best, line) { return Math.abs(line - value) < reach && (best === null || Math.abs(line - value) < Math.abs(best - value)) ? line : best; }, null);
      };
      var start = near(out[axis]), end = near(out[axis] + out[size]), last = out[axis] + out[size];
      if (edge === 'move') {
        if (start !== null) { out[axis] = start; } else if (end !== null) { out[axis] = end - out[size]; }
        out[axis] = Math.max(0, Math.min(screen[axis] - out[size], out[axis]));
      } else if (edge.indexOf(ends[0]) >= 0 && start !== null && last - start >= arrange.MIN[axis]) {
        out[axis] = start;
        out[size] = last - start;
      } else if (edge.indexOf(ends[1]) >= 0 && end !== null && end - out[axis] >= arrange.MIN[axis]) {
        out[size] = end - out[axis];
      }
    });
    return out;
  }
  // Takes an answer of arrange.js: where every card will be.
  function settle(answer) {
    held.answer = answer;
    held.result = copy(answer.set);
    held.result[held.card] = answer.box.slice();
    showHeld();
  }
  function showHeld() {
    held.boxes = copy(held.result || held.base);
    if (held.edge === 'move') {
      held.landing = held.result ? held.result[held.card] : null;
      held.boxes[held.card] = held.hand;   // it follows the pointer, over the place where it will land
    }
    drawScreen();
  }
  function pull(event) {
    var screen = SCREENS[side], scale = screenScale();
    var box = pulled(held.base[held.card], held.edge, (event.clientX - held.x) / scale, (event.clientY - held.y) / scale, screen);
    if (!event.altKey) { box = snapped(box, held.edge, held.base, held.card, screen, scale); }
    held.hand = box;
    if (held.edge !== 'move') { settle(arrange.resize(held.base, held.card, box, screen[0], screen[1], held.answer)); return; }
    var answer = arrange.move(held.base, held.card, box, screen[0], screen[1], held.answer);
    if (!answer) { return; }
    // The others wait a moment before they make room, so a card that only passes does not stir them.
    if (!held.answer || held.answer.key === answer.key) {
      window.clearTimeout(held.timer);
      held.timer = held.later = null;
      settle(answer);
      return;
    }
    held.later = answer;
    if (!held.timer) {
      var gesture = held;
      held.timer = window.setTimeout(function () {
        if (held !== gesture) { return; }
        held.timer = null;
        if (held.later) { settle(held.later); held.later = null; }
      }, MOVE_WAIT);
    }
    showHeld();
  }
  function letGo(keep) {
    if (!held) { return; }
    var gesture = held, screen = SCREENS[side];
    if (keep && gesture.later) { settle(gesture.later); }
    window.clearTimeout(gesture.timer);
    if (keep && gesture.answer && gesture.edge !== 'move') { settle(arrange.finish(gesture.answer, gesture.card, screen[0], screen[1])); }
    held = null;
    byId('screen').classList.remove('busy', 'moving');
    if (boxOf(gesture.card)) { boxOf(gesture.card).classList.remove('held'); }
    if (keep && gesture.result) { keepBoxes(withBoxes(savedBoxes(), side, gesture.result)); } else { drawScreen(); }
  }

  byId('screen').addEventListener('pointerdown', function (event) {
    var part = held || event.button !== 0 ? null : partAt(event);
    if (!part || !state) { return; }
    event.preventDefault();
    var screen = SCREENS[side];
    held = { card: part.card, edge: part.edge, id: event.pointerId, x: event.clientX, y: event.clientY, base: arrange.tidy(boxesOf(side), screen[0], screen[1]), moved: false };
    boxOf(part.card).focus();
    try { byId('screen').setPointerCapture(event.pointerId); } catch (e) { /* the pointer is gone */ }
  });
  byId('screen').addEventListener('pointermove', function (event) {
    if (!held) { showPart(partAt(event)); return; }
    if (event.pointerId !== held.id) { return; }
    if (!held.moved) {
      if (Math.abs(event.clientX - held.x) + Math.abs(event.clientY - held.y) < 4) { return; }
      held.moved = true;
      byId('screen').classList.add('busy');
      byId('screen').classList.toggle('moving', held.edge === 'move');
      boxOf(held.card).classList.add('held');
    }
    pull(event);
  });
  byId('screen').addEventListener('pointerleave', function () { if (!held) { showPart(null); } });
  document.addEventListener('pointerup', function (event) { if (held && event.pointerId === held.id) { letGo(true); } });
  document.addEventListener('pointercancel', function (event) { if (held && event.pointerId === held.id) { letGo(false); } });
  window.addEventListener('blur', function () { letGo(false); });
  window.addEventListener('resize', function () { letGo(false); drawScreen(); });
  byId('cards').addEventListener('toggle', drawScreen);
  document.addEventListener('keydown', function (event) {
    if (event.key === 'Escape') { letGo(false); return; }
    var box = event.target.closest('.box'), by = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
    if (!box || held || !Object.prototype.hasOwnProperty.call(by, event.key)) { return; }
    event.preventDefault();
    // The arrows move a card; with Shift they move its right and its bottom border.
    var card = box.getAttribute('data-card'), screen = SCREENS[side], x = by[event.key][0], y = by[event.key][1];
    var base = arrange.tidy(boxesOf(side), screen[0], screen[1]);
    var to = pulled(base[card], event.shiftKey ? (x ? 'e' : 's') : 'move', x * 12, y * 12, screen);
    var answer = event.shiftKey
      ? arrange.finish(arrange.resize(base, card, to, screen[0], screen[1]), card, screen[0], screen[1])
      : arrange.step(base, card, to, x < 0 ? 'left' : x ? 'right' : y < 0 ? 'up' : 'down', screen[0], screen[1]);
    if (!answer) { return; }
    var pixels = copy(answer.set), percent = function (value, all) { return Math.round(100 * value / all) + ' %'; };
    pixels[card] = answer.box;
    setText(byId('card-moved'), t('cards.' + card) + ': ' + [percent(answer.box[0], screen[0]), percent(answer.box[1], screen[1]), percent(answer.box[2], screen[0]), percent(answer.box[3], screen[1])].join(', '));
    keepBoxes(withBoxes(savedBoxes(), side, pixels));
  });
  byId('screen-side').addEventListener('click', function (event) {
    var choice = event.target.closest('button');
    if (!choice) { return; }
    letGo(false);
    side = choice.getAttribute('data-side');
    drawScreen();
  });
  byId('screen-auto').addEventListener('click', function () {
    var boxes = copy(savedBoxes());
    delete boxes[side];
    keepBoxes(boxes);
  });

  function render(next) {
    state = next;
    setText(byId('status-text'), next.status.text);
    byId('dot').className = 'dot dot-' + next.status.dot;
    renderButtons(next.status.buttons);

    var views = document.querySelectorAll('[data-view]');
    for (var i = 0; i < views.length; i += 1) {
      views[i].hidden = views[i].getAttribute('data-view') !== next.view;
    }
    var platformOnly = document.querySelectorAll('[data-platform]');
    for (var j = 0; j < platformOnly.length; j += 1) {
      platformOnly[j].hidden = platformOnly[j].getAttribute('data-platform') !== next.platform;
    }
    renderRows(next.rows);
    if (next.helpPanel !== lastHelpPanel) {
      byId('help-panel').open = next.helpPanel;
      lastHelpPanel = next.helpPanel;
    }

    renderTheme(next.settings.theme || 'classic');
    setChecked('set_autostart', next.settings.autostart);
    setChecked('set_keep_awake', next.settings.keepAwake);
    setChecked('set_keep_landscape', next.settings.keepLandscape);
    setChecked('set_keep_phone', next.settings.keepPhone);
    for (var name in next.settings.cards) {
      if (Object.prototype.hasOwnProperty.call(next.settings.cards, name)) {
        setChecked('set_card_' + name, next.settings.cards[name]);
      }
    }
    renderOrder(next.settings.cardOrder.join());
    renderShape('clock', next.settings.clockShape);
    renderShape('ai', next.settings.aiShape);
    renderBoxes();
    renderWeather(next.settings.weather, next.weather);
    var chosen = next.settings.serialTail ? next.settings.serialTail : null;
    setText(byId('value-phone'), next.phone ? phoneText(next.phone) : (chosen || t('value.automatic')));
    setText(byId('value-browser'), next.settings.browser || t('value.automatic'));
    setText(byId('value-port'), next.port === null ? t('value.unknown') : next.port);
    setText(byId('version'), next.version);
    renderAi(next.ai);

    var hint = byId('close-hint');
    hint.hidden = !next.closeHint;
    setText(byId('close-hint-text'), t(next.platform === 'macos' ? 'close.hint.macos' : 'close.hint.windows'));

    if (next.selftest) { report(next); }
  }

  function visibleActions() {
    var found = [];
    var nodes = document.querySelectorAll('[data-action]');
    for (var i = 0; i < nodes.length; i += 1) {
      if (nodes[i].closest('[hidden]')) { continue; }
      var name = nodes[i].getAttribute('data-action');
      if (found.indexOf(name) < 0) { found.push(name); }
    }
    return found;
  }

  function cspProbes() {
    if (probes.inline !== null) { return; }
    // An inline script must not run under script-src 'self'.
    var inline = document.createElement('script');
    inline.textContent = 'window.__pulsoInlineRan = true;';
    document.head.appendChild(inline);
    probes.inline = window.__pulsoInlineRan !== true;
    // Code built from a string must be refused (no 'unsafe-eval').
    try {
      (new Function('return 1'))();
      probes.dynamic = false;
    } catch (e) {
      probes.dynamic = true;
    }
  }

  function report(current) {
    cspProbes();
    var rows = [];
    var rowStates = [];
    for (var i = 0; i < current.rows.length; i += 1) {
      rows.push(current.rows[i].id);
      rowStates.push(current.rows[i].state);
    }
    var info = {
      statusKey: current.status.key,
      statusText: byId('status-text').textContent,
      view: current.view,
      actions: visibleActions(),
      rows: rows,
      rowStates: rowStates,
      helpPanelOpen: byId('help-panel').open,
      href: location.href,
      origin: location.origin,
      cspInlineBlocked: probes.inline,
      cspEvalBlocked: probes.dynamic,
      cspViolations: probes.violations
    };
    invoke('report_rendered', { info: info }).then(null, function () { return null; });
  }

  function refresh() {
    if (!invoke || busy) { return; }
    busy = true;
    invoke('get_state').then(function (next) {
      busy = false;
      render(next);
    }, function () {
      busy = false;
    });
  }

  document.addEventListener('securitypolicyviolation', function (event) {
    probes.violations.push(event.violatedDirective);
  });

  document.addEventListener('click', function (event) {
    var target = event.target.closest('[data-action]');
    if (!target || target.tagName === 'INPUT') { return; }
    var value = target.getAttribute('data-value');
    run(target.getAttribute('data-action'), value === null ? undefined : value);
  });

  document.addEventListener('change', function (event) {
    var input = event.target;
    if (input.closest('.card-row')) { switchCard(input.closest('.card-row').getAttribute('data-card'), input.checked); return; }
    if (input.tagName === 'INPUT' && input.type === 'checkbox' && input.hasAttribute('data-action')) {
      run(input.getAttribute('data-action'), input.checked ? 'on' : 'off');
    }
  });

  if (!invoke) { return; }
  invoke('get_texts').then(function (pairs) {
    for (var i = 0; i < pairs.length; i += 1) { texts[pairs[i][0]] = pairs[i][1]; }
    applyTexts();
    refresh();
    window.setInterval(refresh, POLL_MS);
  }, function () { return null; });
}());
