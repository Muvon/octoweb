//! First-run page, shown once in the first tab of a new profile.
//!
//! It offers what other browsers offer on first run: becoming the default
//! browser and importing history. It triggers no macOS permission prompt:
//! camera, microphone, location and notifications are asked for when a site
//! or a meeting first needs them, and Settings → Permissions lists them all.
//!
//! IPC message sent to Rust: { type: "onboarding", action: { op, ... } }

use serde::Deserialize;

use crate::system_permissions::{self, Permission};

/// What the first-run page asks for.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Action {
	DefaultBrowser,
	Import {
		source: String,
	},
	/// Open Settings on its Permissions tab.
	Permissions,
	/// Leave the page for the home page.
	Done,
}

fn state_json() -> serde_json::Value {
	serde_json::json!({
		"default_browser": system_permissions::entry(Permission::DefaultBrowser),
		"sources": crate::history_import::sources_json(),
	})
}

/// Script that updates the page after the default browser changed.
pub fn state_script() -> String {
	format!("window.__onboardingState && window.__onboardingState({})", state_json())
}

/// Script that shows how a history import ended.
pub fn import_done_script(outcome: &str) -> String {
	format!(
		"window.__onboardingImportDone && window.__onboardingImportDone({})",
		serde_json::Value::String(outcome.to_string())
	)
}

/// JSON placed inside the page's script element.
fn inline_json(value: &serde_json::Value) -> String {
	value
		.to_string()
		.replace('<', "\\u003c")
		.replace('>', "\\u003e")
		.replace('&', "\\u0026")
}

pub fn html() -> String {
	let shortcuts = crate::keybindings::Keymap::load().ui_json();
	PAGE.replace("/*@@THEME@@*/", crate::theme::CSS)
		.replace("@@OCTOPUS_BRAND@@", crate::icons::OCTOPUS_BRAND)
		.replace("@@SHORTCUTS@@", &inline_json(&shortcuts))
		.replace("@@STATE@@", &inline_json(&state_json()))
}

const PAGE: &str = r##"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Welcome to Octoweb</title>
<style>/*@@THEME@@*/
  * { box-sizing: border-box; margin: 0; padding: 0; }

  html, body {
    width: 100%;
    min-height: 100%;
    background: var(--canvas);
    font-family: var(--font-text);
    -webkit-font-smoothing: antialiased;
    color: var(--label);
  }

  body { display: flex; overflow-y: auto; padding: 48px 24px; }

  .container {
    width: min(100%, 560px);
    margin: auto;
    animation: onboardingIn var(--t-pop) var(--spring);
  }
  @keyframes onboardingIn {
    from { opacity: 0; transform: translateY(8px); }
    to { opacity: 1; transform: none; }
  }

  .octopus {
    width: 40px;
    height: 40px;
    margin: 0 auto 12px;
    color: var(--brand);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .octopus svg { width: 100%; height: 100%; }

  h1 {
    font-family: var(--font-display);
    font-size: 22px;
    font-weight: 600;
    letter-spacing: -0.025em;
    text-align: center;
    margin-bottom: 6px;
  }

  .lead { text-align: center; font-size: 13px; color: var(--label-2); margin-bottom: 24px; }

  .card {
    background: var(--fill);
    box-shadow: 0 0 0 0.5px var(--hairline);
    border-radius: var(--r-card);
    margin-bottom: 10px;
  }

  .step { display: flex; align-items: center; gap: 12px; padding: 12px 14px; flex-wrap: wrap; }
  .step + .step { box-shadow: 0 0.5px 0 var(--hairline) inset; }
  .step-text { flex: 1; min-width: 220px; }
  .step h2 { font-size: 13px; font-weight: 600; margin-bottom: 2px; }
  .step p { font-size: 11px; line-height: 1.4; color: var(--label-2); }

  select {
    min-height: 24px;
    max-width: 150px;
    padding: 2px 24px 2px 8px;
    font: 13px var(--font-text);
    color: var(--label);
    background-color: var(--fill);
    border: none;
    border-radius: var(--r-ctl);
    box-shadow: 0 0 0 0.5px var(--hairline);
  }

  .btn {
    min-height: 24px;
    padding: 4px 12px;
    border: none;
    border-radius: var(--r-capsule);
    background: var(--fill-hover);
    color: var(--label);
    font: 600 13px var(--font-text);
    cursor: pointer;
    transition: filter var(--t-fast) var(--ease), transform var(--t-fast) var(--ease);
  }
  .btn:hover { filter: brightness(1.08); }
  .btn:active { filter: brightness(0.92); transform: scale(0.96); }
  .btn:disabled { opacity: .45; cursor: default; }
  .btn[hidden] { display: none; }
  .btn.primary { background: var(--accent); color: var(--on-accent); }
  .btn:focus-visible, select:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }

  .keys {
    list-style: none;
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px 16px;
    margin: 20px 4px 24px;
    font-size: 12px;
    color: var(--label-2);
  }
  .keys li { display: flex; justify-content: space-between; align-items: center; gap: 8px; }
  kbd.kbd { font-size: 11px; padding: 2px 6px; }

  .finish { display: flex; justify-content: center; }
  .finish .btn { min-height: 30px; padding: 6px 18px; }

  @media (prefers-reduced-motion: reduce) { .container { animation: none; } }
</style>
</head>
<body>
<main class="container">
  <div class="octopus" aria-hidden="true">@@OCTOPUS_BRAND@@</div>
  <h1>Welcome to Octoweb</h1>
  <p class="lead">Both steps are optional. Each one stays available in Settings.</p>

  <section class="card" aria-label="Set up">
    <div class="step">
      <div class="step-text">
        <h2>Make Octoweb your default browser</h2>
        <p id="default-hint" aria-live="polite">Links you click in other apps open here. macOS asks you to confirm.</p>
      </div>
      <button class="btn" id="default-run">Make default</button>
    </div>
    <div class="step">
      <div class="step-text">
        <h2><label for="import-source">Bring your history</label></h2>
        <p id="import-hint" aria-live="polite">Adds another browser's most recent pages to your history, so the command palette finds them. Nothing is changed in the other browser.</p>
      </div>
      <select id="import-source"></select>
      <button class="btn" id="import-run">Import</button>
    </div>
  </section>

  <section class="card" aria-label="Permissions">
    <div class="step">
      <div class="step-text">
        <h2>Permissions are asked for when needed</h2>
        <p>Octoweb needs no macOS permission to browse. Camera, microphone and location are asked for when a site first wants one, and notifications at your first meeting alert. Settings lists them all, so an answer can be changed later.</p>
      </div>
      <button class="btn" id="permissions-open">Open Permissions</button>
    </div>
  </section>

  <ul class="keys" id="keys" aria-label="Keyboard shortcuts"></ul>

  <div class="finish"><button class="btn primary" id="done">Start browsing</button></div>
</main>
<script>
(function() {
  function send(action) {
    window.webkit.messageHandlers.ipc.postMessage(JSON.stringify({ type: 'onboarding', action: action }));
  }

  var defaultRun = document.getElementById('default-run');
  var defaultHint = document.getElementById('default-hint');
  var defaultHintText = defaultHint.textContent;
  var importSource = document.getElementById('import-source');
  var importRun = document.getElementById('import-run');
  var importHint = document.getElementById('import-hint');

  // Sent again whenever macOS reports a change, e.g. after its own
  // "change default browser?" dialog.
  window.__onboardingState = function(state) {
    var entry = state.default_browser;
    defaultRun.hidden = !entry.action;
    if (entry.granted) defaultHint.textContent = 'Octoweb is your default browser.';
    else defaultHint.textContent = entry.action ? defaultHintText : entry.state + '.';
    if (!importSource.options.length) {
      state.sources.forEach(function(source) {
        var option = document.createElement('option');
        option.value = source.id;
        option.textContent = source.name;
        importSource.appendChild(option);
      });
    }
  };

  defaultRun.addEventListener('click', function() { send({ op: 'default_browser' }); });

  importRun.addEventListener('click', function() {
    importRun.disabled = true;
    importHint.textContent = 'Reading ' + importSource.options[importSource.selectedIndex].text + '’s history…';
    send({ op: 'import', source: importSource.value });
  });
  window.__onboardingImportDone = function(outcome) {
    importRun.disabled = false;
    importHint.textContent = outcome;
  };

  document.getElementById('permissions-open').addEventListener('click', function() { send({ op: 'permissions' }); });
  document.getElementById('done').addEventListener('click', function() { send({ op: 'done' }); });

  // The four shortcuts that reach everything else, as currently bound.
  var SHORTCUTS = [
    ['command_palette', 'Find a tab, a page or a command'],
    ['sidebar', 'Ask the assistant'],
    ['shortcuts', 'See every shortcut'],
    ['settings', 'Open Settings']
  ];
  var bound = @@SHORTCUTS@@;
  var actions = bound && Array.isArray(bound.actions) ? bound.actions : [];
  var keys = document.getElementById('keys');
  SHORTCUTS.forEach(function(shortcut) {
    var action = actions.find(function(item) { return item.id === shortcut[0]; });
    if (!action || !Array.isArray(action.keys) || !action.keys.length) return;
    var row = document.createElement('li');
    var label = document.createElement('span');
    label.textContent = shortcut[1];
    var kbd = document.createElement('kbd');
    kbd.className = 'kbd';
    kbd.textContent = action.keys.join('');
    row.append(label, kbd);
    keys.appendChild(row);
  });

  window.__onboardingState(@@STATE@@);
})();
</script>
</body>
</html>"##;

#[cfg(test)]
mod tests {
	use super::*;

	fn action(json: &str) -> Action {
		serde_json::from_str(json).unwrap()
	}

	#[test]
	fn actions_parse_from_page_json() {
		assert!(matches!(action(r#"{"op":"default_browser"}"#), Action::DefaultBrowser));
		assert!(
			matches!(action(r#"{"op":"import","source":"safari"}"#), Action::Import { source } if source == "safari")
		);
		assert!(matches!(action(r#"{"op":"permissions"}"#), Action::Permissions));
		assert!(matches!(action(r#"{"op":"done"}"#), Action::Done));
	}
}
