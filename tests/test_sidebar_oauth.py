"""Run with python3 tests/test_sidebar_oauth.py (CHROME may name a Chromium binary)."""
from sidebar_harness import check_sidebar


def test_sidebar_oauth():
    check_sidebar("""
        new Promise(done => setTimeout(done, 0)).then(() => {
          const assert = (ok, msg) => { if (!ok) throw Error(msg); };
          const card = () => document.querySelector('.oauth-card');
          const actions = () => ipcMessages.filter(m => m.type === 'oauth_action');
          const pending = {id: 'same-id', server: '<calendar>', host: 'login.example',
                           via: 'tap-run-id', status: 'pending'};
          const status = (sid, state) => window.__setOAuthCards(sid, [{...pending, status: state}]);
          window.__addSession(1, 'First', 'octoweb', 'ready');
          window.__addSession(2, 'Second', 'octoweb', 'ready');
          window.__switchSession(1);
          const draft = document.querySelector('#prompt-input');
          draft.value = 'unsent draft';
          draft.dispatchEvent(new Event('input'));
          draft.setSelectionRange(1, 5);
          draft.focus();
          ipcMessages.length = 0;
          status(2, 'pending');
          assert(!card() && document.querySelector('.session-tab[data-sid="2"][data-oauth]'),
                 'inactive sign-in was not scoped to its chat');
          status(1, 'pending');
          const first = card();
          assert(first && first.textContent.includes('<calendar>') && !first.querySelector('calendar')
            && first.textContent.includes('login.example') && first.textContent.includes('specialist'),
            'sign-in metadata was not rendered as text');
          status(1, 'pending');
          assert(card() === first && document.querySelectorAll('.oauth-card').length === 1,
                 'duplicate frame added a card');
          assert(draft.value === 'unsent draft' && draft.selectionStart === 1 && draft.selectionEnd === 5
            && document.activeElement === draft, 'card update touched draft or focus');
          const open = first.querySelector('button.primary');
          const skip = first.querySelector('button.default');
          draft.dispatchEvent(new KeyboardEvent('keydown', {key:'Tab', shiftKey:true, bubbles:true, cancelable:true}));
          assert(document.activeElement === open, 'keyboard could not reach sign-in');
          open.dispatchEvent(new KeyboardEvent('keydown', {key:'Enter', ctrlKey:true, bubbles:true, cancelable:true}));
          open.click();
          open.click();
          skip.click();
          assert(actions().length === 1 && actions()[0].open === true
            && actions()[0].id === pending.id && actions()[0].sid === 1
            && Object.keys(actions()[0]).length === 4, 'open did not send exactly one scoped OAuth action');
          status(1, 'opening');
          assert(open.textContent === 'Reopen sign-in' && first.textContent.includes('Waiting for sign-in'),
                 'waiting state did not offer to reopen the sign-in');
          open.click();
          assert(actions().length === 2 && actions()[1].open, 'reopen was not routed');
          status(1, 'opening');
          skip.click();
          skip.click();
          assert(actions().length === 3 && !actions()[2].open, 'duplicate or missing skip');
          status(1, 'opening');
          open.focus();
          status(1, 'finishing');
          const note = first.querySelector('[role=status]');
          assert(note.textContent.includes('Finishing sign-in') && document.activeElement === note,
                 'finishing state did not explain the wait or move focus off the hidden button');
          assert(open.closest('.a2ui-row').hidden && [open, skip].every(b => b.getAttribute('aria-disabled') === 'true'),
                 'finishing state left actions available');
          open.click();
          skip.click();
          assert(actions().length === 3, 'finishing state dispatched an OAuth action');
          status(1, 'retry');
          assert(note.textContent.includes('try again') && open.textContent === 'Sign in'
            && !open.closest('.a2ui-row').hidden && open.getAttribute('aria-disabled') === 'false'
            && document.querySelector('.session-tab[data-sid="1"][data-oauth]'),
            'an unfinished sign-in did not offer to try again');
          open.click();
          open.click();
          assert(actions().length === 4 && actions()[3].open && actions()[3].id === pending.id,
                 'trying again was not routed once');
          for (const [state, text] of Object.entries({
            local_expired:'Timed out', connected:'Connected', failed:'failed', cancelled:'cancelled', expired:'expired'
          })) {
            status(1, state);
            assert(first.querySelector('[role=status]').textContent.includes(text)
              && open.closest('.a2ui-row').hidden, 'terminal card should be read-only: ' + state);
            open.click();
            skip.click();
          }
          assert(actions().length === 4, 'terminal cards remained actionable');
          window.__setOAuthCards(1, []);
          const shown = document.querySelectorAll('.oauth-card').length;
          status(1, 'cancelled'); // A remount replays a finished request.
          assert(!first.isConnected && document.querySelectorAll('.oauth-card').length === shown,
                 'finished sign-in came back as a card');
          window.__switchSession(2);
          assert(card() !== first, 'same request ID crossed chat boundaries');
          const stale = card().querySelector('button.primary');
          window.__setOAuthCards(2, []);
          stale.click();
          assert(!card() && actions().length === 4, 'disconnected card sent an action');
          status(2, 'pending');
          window.__removeSession(2, true); // Workspace unmount.
          window.__addSession(2, 'Second', 'octoweb', 'ready');
          status(2, 'opening'); // Rust replays the live snapshot.
          window.__switchSession(2);
          assert(card().querySelector('button.primary').textContent === 'Reopen sign-in',
                 'workspace remount lost sign-in state');
          window.__removeSession(2);
          status(2, 'pending'); // A late update must not resurrect a closed chat.
          window.__switchSession(1);
          assert(!document.querySelector('.session-tab[data-sid="2"]')
            && draft.value === 'unsent draft' && draft.selectionStart === 1 && draft.selectionEnd === 5,
            'close/remount changed the other chat draft or kept a stale chat');
          assert(!ipcMessages.some(m => m.type === 'acp_prompt'), 'OAuth submitted a prompt');
          if (window.sidebarError) throw Error(window.sidebarError);
        }).then(() => document.body.textContent = 'PASS',
                 e => document.body.textContent = 'FAIL: ' + e.message);
    """)


if __name__ == "__main__":
    test_sidebar_oauth()
