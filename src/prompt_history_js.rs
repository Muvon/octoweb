/// Reusable prompt-history JavaScript module.
///
/// Both the inline AI edit (⌘⇧E) and the AI sidebar assistant embed this.
/// Call `createPromptHistory(inputEl, ghostEl, placeholder, onResize)` to wire
/// up Ctrl+P/N navigation, Ctrl+R reverse search, and Ctrl+E ghost completion.
pub fn prompt_history_js() -> &'static str {
	r#"
function createPromptHistory(inputEl, ghostEl, defaultPlaceholder, onResize) {
  var history = [];
  var histIdx = -1;
  var savedDraft = '';
  var ghostText = '';
  var searchMode = false;
  var searchQuery = '';
  var searchIdx = -1;
  var searchMatch = '';

  function escHtml(s) {
    return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  }

  // ── Ghost text autocomplete ───────────────────────────────────────────

  function findPrefixMatch(text) {
    if (!text) return '';
    var lower = text.toLowerCase();
    for (var i = 0; i < history.length; i++) {
      if (history[i].toLowerCase().indexOf(lower) === 0 && history[i].length > text.length) {
        return history[i];
      }
    }
    return '';
  }

  function updateGhost() {
    var val = inputEl.value;
    if (!val || histIdx >= 0 || searchMode || inputEl.selectionStart !== val.length) {
      ghostText = '';
      ghostEl.innerHTML = '';
      return;
    }
    var match = findPrefixMatch(val);
    if (match) {
      ghostText = match;
      var suffix = match.substring(val.length);
      ghostEl.innerHTML = '<span style="visibility:hidden">' + escHtml(val) + '</span>' + escHtml(suffix);
    } else {
      ghostText = '';
      ghostEl.innerHTML = '';
    }
  }

  function clearGhost() {
    ghostText = '';
    ghostEl.innerHTML = '';
  }

  // ── Reverse incremental search (Ctrl+R) ───────────────────────────────

  function findReverseMatch(query, startFrom) {
    if (!query) return -1;
    var lower = query.toLowerCase();
    for (var i = startFrom; i < history.length; i++) {
      if (history[i].toLowerCase().indexOf(lower) !== -1) {
        return i;
      }
    }
    return -1;
  }

  function enterSearchMode() {
    if (!searchMode) {
      savedDraft = inputEl.value;
      searchMode = true;
      searchQuery = '';
      searchIdx = 0;
    }
    updateSearchDisplay();
  }

  function exitSearchMode(restore) {
    searchMode = false;
    inputEl.placeholder = defaultPlaceholder;
    clearGhost();
    if (restore) {
      inputEl.value = savedDraft;
    } else {
      inputEl.value = searchMatch || searchQuery;
    }
    searchMatch = '';
    searchQuery = '';
    searchIdx = -1;
    onResize();
  }

  // Take what was found, or the draft again when nothing was.
  function acceptSearch() {
    exitSearchMode(!searchMatch);
  }

  function updateSearchDisplay() {
    inputEl.placeholder = "(reverse-i-search)`" + searchQuery + "':";
    inputEl.value = searchQuery;
    if (!searchQuery) {
      searchMatch = '';
      ghostEl.innerHTML = '';
      onResize();
      return;
    }
    var idx = findReverseMatch(searchQuery, searchIdx);
    if (idx !== -1) {
      searchIdx = idx;
      searchMatch = history[idx];
      ghostEl.innerHTML = escHtml(searchMatch);
    } else {
      searchMatch = '';
      ghostEl.innerHTML = '';
    }
    onResize();
  }

  function cycleSearchNext() {
    if (!searchQuery) return;
    var idx = findReverseMatch(searchQuery, searchIdx + 1);
    if (idx !== -1) {
      searchIdx = idx;
      searchMatch = history[idx];
      ghostEl.innerHTML = escHtml(searchMatch);
      onResize();
    }
  }

  // ── Input event ───────────────────────────────────────────────────────

  inputEl.addEventListener('input', function(e) {
    if (searchMode) {
      if (!e.isComposing) searchTyped();
      return;
    }
    onResize();
    updateGhost();
  });

  // Text that did not come key by key, as from an input method or dictation.
  function searchTyped() {
    searchQuery = inputEl.value;
    searchIdx = 0;
    updateSearchDisplay();
  }
  inputEl.addEventListener('compositionend', function() {
    if (searchMode) searchTyped();
  });
  // Clicking Send must send the prompt on show, not the letters searched for.
  inputEl.addEventListener('blur', function() {
    if (searchMode) acceptSearch();
  });

  // ── Keyboard handler ──────────────────────────────────────────────────
  // Returns true if the event was handled (caller should NOT process it).

  // On a layout without Latin letters the key is known by its position.
  function isCtrl(e, letter) {
    if (!e.ctrlKey) return false;
    return e.key === letter || (/^[^\x00-\x7f]$/.test(e.key) && e.code === 'Key' + letter.toUpperCase());
  }

  function handleKeydown(e) {
    // An input method has these keys first.
    if (e.isComposing || e.keyCode === 229) return false;
    // ── Search mode ─────────────────────────────────────────────────────
    if (searchMode) {
      if (e.key === 'Escape') {
        e.preventDefault();
        exitSearchMode(true);
        return true;
      }
      if (isCtrl(e, 'r')) {
        e.preventDefault();
        cycleSearchNext();
        return true;
      }
      if (e.key === 'Enter') {
        e.preventDefault();
        acceptSearch();
        return true;
      }
      if (isCtrl(e, 'e')) {
        e.preventDefault();
        acceptSearch();
        return true;
      }
      if (e.key === 'Backspace') {
        e.preventDefault();
        if (searchQuery.length > 0) {
          searchQuery = searchQuery.slice(0, -1);
          searchIdx = 0;
          updateSearchDisplay();
        } else {
          exitSearchMode(true);
        }
        return true;
      }
      if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault();
        searchQuery += e.key;
        searchIdx = 0;
        updateSearchDisplay();
        return true;
      }
      // ⌘V and the like act on the prompt that was found.
      if (e.metaKey && e.key !== 'Meta') {
        acceptSearch();
        return false;
      }
      e.preventDefault();
      return true;
    }

    // ── Normal mode ─────────────────────────────────────────────────────
    if (isCtrl(e, 'r')) {
      if (history.length === 0) return false;
      e.preventDefault();
      enterSearchMode();
      return true;
    }
    if (isCtrl(e, 'p')) {
      if (history.length === 0) return false;
      e.preventDefault();
      if (histIdx === -1) {
        savedDraft = inputEl.value;
        histIdx = 0;
      } else if (histIdx < history.length - 1) {
        histIdx++;
      } else {
        return true;
      }
      inputEl.value = history[histIdx];
      clearGhost();
      onResize();
      return true;
    }
    if (isCtrl(e, 'n')) {
      if (histIdx === -1) return false;
      e.preventDefault();
      if (histIdx > 0) {
        histIdx--;
        inputEl.value = history[histIdx];
      } else {
        histIdx = -1;
        inputEl.value = savedDraft;
      }
      clearGhost();
      onResize();
      return true;
    }
    if (isCtrl(e, 'e')) {
      if (ghostText) {
        e.preventDefault();
        inputEl.value = ghostText;
        clearGhost();
        histIdx = -1;
        onResize();
        return true;
      }
      return false;
    }
    if (isCtrl(e, 'u')) {
      e.preventDefault();
      var pos = inputEl.selectionStart;
      inputEl.value = inputEl.value.substring(pos);
      inputEl.selectionStart = inputEl.selectionEnd = 0;
      clearGhost();
      onResize();
      return true;
    }
    return false;
  }

  inputEl.addEventListener('keydown', function(e) {
    if (handleKeydown(e)) {
      // This module is registered before each surface's own key handler.
      // Stop later listeners on the same input from submitting an accepted
      // reverse-search result or closing after search-mode Escape.
      e.stopImmediatePropagation();
    }
  });

  // ── Public API ────────────────────────────────────────────────────────

  return {
    setHistory: function(h) {
      history = h || [];
      histIdx = -1;
      savedDraft = '';
      searchMode = false;
      searchQuery = '';
      searchIdx = -1;
      searchMatch = '';
      inputEl.placeholder = defaultPlaceholder;
      // If the user has already typed before history finished loading
      // (common race when Rust pushes setHistory after focus), recompute
      // the ghost immediately so autocomplete becomes visible without
      // waiting for another keystroke.
      if (inputEl.value) {
        updateGhost();
      } else {
        clearGhost();
      }
    },
    getHistory: function() {
      return history.slice();
    },
    resetState: function() {
      histIdx = -1;
      savedDraft = '';
      searchMode = false;
      searchQuery = '';
      searchIdx = -1;
      searchMatch = '';
      inputEl.placeholder = defaultPlaceholder;
      clearGhost();
    },
    isInSearchMode: function() { return searchMode; }
  };
}
"#
}

#[cfg(test)]
mod tests {
	const CHECKS: &str = r##"
const on = {};
const input = { value: '', selectionStart: 0, addEventListener: (type, f) => { on[type] = f; } };
const prompts = createPromptHistory(input, { innerHTML: '' }, 'Ask', () => {});
const key = (k, more) => {
  const e = Object.assign({ key: k, code: '', stopped: false, preventDefault() { e.stopped = true; }, stopImmediatePropagation() {} }, more);
  on.keydown(e);
  return e.stopped;
};
const eq = (got, want, name) => { if (got !== want) { console.error(name + ': ' + JSON.stringify(got)); process.exitCode = 1; } };
const search = draft => { prompts.setHistory(['deploy the site', 'fix the deposit']); input.value = draft; key('r', { ctrlKey: true, code: 'KeyR' }); };

search('draft'); for (const k of 'dep') key(k);
on.blur();
eq(input.value, 'deploy the site', 'clicking Send takes the match');
eq(prompts.isInSearchMode(), false, 'and ends the search');

search('draft'); on.blur();
eq(input.value, 'draft', 'nothing searched keeps the draft');
search('draft'); for (const k of 'xyz') key(k);
on.blur();
eq(input.value, 'draft', 'nothing found keeps the draft');
search('draft'); key('Enter');
eq(input.value, 'draft', 'also on Return');

search(''); for (const k of 'dep') key(k);
key('Meta', { metaKey: true });
eq(prompts.isInSearchMode(), true, 'pressing Command alone changes nothing');
eq(key('v', { metaKey: true }), false, 'Command-V reaches the field');
eq(input.value, 'deploy the site', 'with the match in it');

prompts.setHistory(['one', 'two']); input.value = '';
key('з', { ctrlKey: true, code: 'KeyP' });
eq(input.value, 'one', 'Control-P on a Russian layout');
key('n', { ctrlKey: true, code: 'KeyL' });
eq(input.value, '', 'a Latin layout goes by letter');
eq(key('l', { ctrlKey: true, code: 'KeyP' }), false, 'and not by position');

prompts.setHistory(['日本']); key('r', { ctrlKey: true }); input.value = '日';
eq(key('日', { isComposing: true }), false, 'an input method has the key');
on.input({ isComposing: true }); on.compositionend(); on.blur();
eq(input.value, '日本', 'and what it wrote is searched for');
"##;

	#[test]
	fn searching_prompts_keeps_what_is_on_show() {
		let source = format!("{}\n{CHECKS}", super::prompt_history_js());
		let Some(out) = crate::a2ui_js::run_node("prompt_history", &source, &[]) else {
			return;
		};
		assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
	}
}
