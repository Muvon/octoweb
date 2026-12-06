"""Render the sidebar's user quote and reply in light and dark mode."""
from sidebar_harness import check_sidebar


def test_sidebar_quote():
    script = r"""
    window.addEventListener('load', () => { try {
      function assert(ok, msg) { if (!ok) throw Error(msg); }
      const raw = '> Saved as a hard rule: ' + 'quoted text '.repeat(12) +
                  '\n>\n> <b>literal</b>\nmy reply';
      window.__addSession(1, 'chat', 'octoweb', 'ready');
      window.__switchSession(1);
      window.__injectPrompt(raw);
      assert(ipcMessages.some(m => m.type === 'acp_prompt' && m.text === raw), 'prompt changed');
      function check() {
        const bubble = document.querySelector('.msg.user .msg-bubble');
        const quote = bubble.querySelector('blockquote');
        assert(quote && quote.textContent === raw.split('\n').slice(0, 3)
          .map(x => x.replace(/^> ?/, '')).join('\n'), 'missing or incorrect quote');
        assert(!quote.children.length && bubble.innerText.includes('my reply'), 'literal or reply lost');
        const range = document.createRange();
        range.selectNodeContents(quote.nextSibling);
        assert(range.toString() === 'my reply' &&
          range.getBoundingClientRect().top >= quote.getBoundingClientRect().bottom, 'reply not below quote');
        assert(parseFloat(getComputedStyle(quote).borderInlineStartWidth) > 0 &&
          quote.scrollWidth <= bubble.clientWidth, 'missing quote rail or overflow');
        bubble.querySelector('.msg-copy').click();
        assert(ipcMessages.pop().text === raw, 'copy changed');
      }
      check();
      const code = '```txt\n> not a reply\n```';
      window.__replayMessages(1, [{role:'user', text:raw}, {role:'user', text:code}]);
      check();
      assert(!document.querySelectorAll('.msg.user .msg-bubble')[1].querySelector('blockquote'),
             'fenced example changed');
      document.body.textContent = 'PASS';
    } catch (e) { document.body.textContent = 'FAIL: ' + e.message; } });
    """
    for theme in ([], ['--force-dark-mode']):
        check_sidebar(script, '--window-size=420,700', *theme)


if __name__ == '__main__':
    test_sidebar_quote()
