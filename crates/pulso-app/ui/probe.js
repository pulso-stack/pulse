// Self-test only (window label "probe"): no capability names this window, so every app
// command must be denied before it reaches Rust. The outcome goes into the URL fragment,
// which the Rust side reads with WebviewWindow::url(), because this window has no command
// it may use to report.
(function () {
  'use strict';

  function done(result) {
    var node = document.getElementById('status');
    if (node) { node.textContent = result; }
    location.hash = result;
  }

  var api = window.__TAURI__;
  var invoke = (api && api.core && typeof api.core.invoke === 'function') ? api.core.invoke
    : (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke) || null;
  if (!invoke) {
    done('noapi');
    return;
  }

  try {
    invoke('get_state').then(function () {
      done('allowed');
    }, function (err) {
      done('denied:' + encodeURIComponent(String(err)));
    });
  } catch (e) {
    done('threw:' + encodeURIComponent(String(e)));
  }
}());
