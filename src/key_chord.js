  // JS KeyboardEvent.code → the physical key token the Rust keymap understands.
  function codeToToken(code) {
    if (/^Key[A-Z]$/.test(code)) return code.slice(3).toLowerCase();
    if (/^Digit[0-9]$/.test(code)) return code.slice(5);
    if (/^F([1-9]|1[0-2])$/.test(code)) return code.toLowerCase();
    var m = {
      Home: 'home', End: 'end', PageUp: 'pageup', PageDown: 'pagedown',
      Backspace: 'delete', Delete: 'forwarddelete',
      Minus: 'minus', Equal: 'equal', BracketLeft: 'bracketleft', BracketRight: 'bracketright',
      Backslash: 'backslash', Semicolon: 'semicolon', Quote: 'quote', Comma: 'comma',
      Period: 'period', Slash: 'slash', Backquote: 'backquote', Enter: 'return',
      Space: 'space', Tab: 'tab', Escape: 'escape',
      ArrowLeft: 'left', ArrowRight: 'right', ArrowUp: 'up', ArrowDown: 'down'
    };
    return m[code] || null;
  }

  // A keydown as the keymap's canonical chord string ("cmd+shift+p"), or null
  // for a key the keymap doesn't know.
  function chordOf(e) {
    var token = codeToToken(e.code);
    if (!token) return null;
    return (e.metaKey ? 'cmd+' : '') + (e.ctrlKey ? 'ctrl+' : '') +
      (e.altKey ? 'opt+' : '') + (e.shiftKey ? 'shift+' : '') + token;
  }
