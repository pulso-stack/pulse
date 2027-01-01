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
