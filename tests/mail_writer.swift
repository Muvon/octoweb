// Run via cargo test mail_writer_interaction -- --ignored
import AppKit
import WebKit

let app = NSApplication.shared
let config = WKWebViewConfiguration()
config.websiteDataStore = .nonPersistent()
config.userContentController.addUserScript(WKUserScript(
    source: "window.requests = []; window.ipc = {postMessage(s) { requests.push(JSON.parse(s)); }}",
    injectionTime: .atDocumentStart, forMainFrameOnly: true))
let view = WKWebView(frame: NSRect(x: 0, y: 0, width: 800, height: 600), configuration: config)
let window = NSWindow(contentRect: view.frame, styleMask: [.titled], backing: .buffered, defer: false)
window.contentView = view
window.makeKeyAndOrderFront(nil)
window.makeFirstResponder(view)

final class Check: NSObject, WKNavigationDelegate {
    func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
        view.callAsyncJavaScript("""
            const mail = window.__mail, by = id => document.getElementById(id);
            const button = action => document.querySelector('[data-w="' + action + '"]');
            const key = 'reply:a:t';
            const msg = {id:1, date:1, subject:'Test', from:{addr:'a@example.test'},
                         cc:[], to:[], html:'<p>Original conversation</p>', body_loaded:true, seen:false};
            const messages = [msg, ...Array.from({length: 23}, (_, i) =>
                ({...msg, id:i + 2, html:'', text:'Conversation reply ' + (i + 2), seen:true}))];
            const thread = messages => mail.thread({account:'a', thread:'t', messages});
            const press = (key, target = document.activeElement, modifiers = {}) =>
                target.dispatchEvent(new KeyboardEvent('keydown',
                    {key, bubbles:true, cancelable:true, ...modifiers}));
            const pointer = (target, type, coords) => target.dispatchEvent(new PointerEvent(type,
                {pointerId:1, pointerType:'mouse', isPrimary:true, button:0, bubbles:true, ...coords}));
            const expect = (ok, label) => { if (!ok) throw new Error(label); };
            const tick = () => new Promise(resolve => setTimeout(resolve, 320));
            const draftRequest = () => requests.filter(r => r.type === 'ai' && r.kind === 'draft').at(-1);
            const stream = (text, done = false, html = '<p>Generated reply</p>') =>
                mail.draftStream({key, request_id:draftRequest()?.request_id, text, html, done});
            const href = 'https://example.test/guide?a=1&b=2';
            const linkedText = 'Read the [guide](' + href + ').';
            const linkedHtml = '<p>Read the <a href="' + href.replace('&', '&amp;') + '">guide</a>.</p>';
            const linkOf = root => root?.querySelector('a')?.getAttribute('href');
            const htmlLink = html => linkOf(new DOMParser().parseFromString(html, 'text/html'));
            const writer = () => by('composer');
            const ask = () => {
                by('c-write').click();
                expect(document.activeElement === by('w-input'), 'ask should focus its prompt');
                press('Enter');
                expect(!!button('close') && !by('w-input'), 'ask should start writing');
            };
            const sends = () => requests.filter(r => r.type === 'send');
            const noSend = () => expect(!sends().length, 'writer sent mail');
            const sendBlocked = () => {
                press('Enter', writer(), {metaKey:true});
                by('c-send')?.click();
                by('c-later')?.click();
                noSend();
                expect(by('c-send').disabled && by('c-later').disabled, 'Send actions were available with an AI preview');
                expect(by('c-error').textContent.includes('Keep'), 'Send did not explain how to keep the AI draft');
            };

            mail.setup({ws:'w', ai:true, accounts:[{key:'a', identities:[]}]});
            const plainDraft = {account:'a', mode:'new', to:'a@example.test', cc:'', bcc:''};
            mail.openDraft({...plainDraft, key:'draft:first', subject:'First draft', body:'<p>First body</p>'});
            expect(by('c-subject').value === 'First draft' && !by('writer'), 'first ordinary draft did not open');
            mail.openDraft({...plainDraft, key:'draft:second', subject:'Second draft', body:'<p>Second body</p>'});
            expect(by('c-subject').value === 'Second draft' && by('c-body').textContent === 'Second body' &&
                   !by('writer'), 'switching ordinary drafts did not open the second draft');
            ask();
            const fresh = draftRequest();
            expect(fresh.key === 'draft:second' && fresh.item === null && fresh.to === 'a@example.test' &&
                   fresh.subject === 'Second draft' && fresh.body === 'Second body', 'new mail did not ask for itself');
            mail.draftStream({key:fresh.key, request_id:fresh.request_id, text:'New mail', html:'<p>New mail</p>', done:true});
            button('keep').click();
            expect(by('c-body').innerText.trim() === 'New mail' && document.execCommand('undo') &&
                   by('c-body').innerText.trim() === 'Second body', 'Keep or undo failed in a new mail');
            mail.open('a','t',false);
            thread(messages);
            mail.openDraft({key, account:'a', thread:'t', thread_account:'a', mode:'reply', to:'a@example.test',
                            cc:'', bcc:'', subject:'Re: Test', body:'<p>Original notes</p>'});
            await tick();
            const cmdJ = {metaKey:true};
            press('j', by('c-body'), cmdJ);
            const askPrompt = by('w-input');
            expect(!!askPrompt, 'Cmd-J did not open the writer');
            expect(!press('j', askPrompt, {...cmdJ, repeat:true}) && by('w-input') === askPrompt,
                   'repeated Cmd-J toggled the writer closed');
            press('j', askPrompt, cmdJ);
            expect(!by('writer') && !press('j', by('c-body'), {...cmdJ, repeat:true}) && !by('writer'),
                   'repeated Cmd-J reopened the writer');
            ask();
            const detail = by('detail-pane');
            expect(detail.scrollTop > detail.clientHeight, 'fixture did not scroll through a long thread');
            const stop = button('close'), writingTop = detail.scrollTop;
            const stopRect = stop.getBoundingClientRect();
            const stopX = stopRect.x + stopRect.width / 2, stopY = stopRect.y + stopRect.height / 2;
            expect(stop.contains(document.elementFromPoint(stopX, stopY)), 'Stop failed initial hit test');
            stream('<b>First line</b>\\n'.repeat(60), false, null);
            expect(Math.abs(detail.scrollTop - writingTop) < 1 && stop.contains(document.elementFromPoint(stopX, stopY)),
                   'streaming moved the Stop hit target (y: ' + stopY + ' → ' +
                   (stop.getBoundingClientRect().top + stopRect.height / 2) + ')');
            const preview = by('w-draft'), caret = preview.querySelector('.caret');
            expect(caret && preview.textContent.includes('<b>First line</b>') && !preview.querySelector('b'),
                   'plain streaming fallback was not escaped');
            stream(linkedText, false, linkedHtml);
            expect(linkOf(preview) === href && preview.querySelector('.caret') === caret,
                   'streamed HTML did not render the real link and preserve the caret');
            sendBlocked();
            mail.focus();
            expect(writer().contains(document.activeElement) && document.activeElement.tagName !== 'INPUT',
                   'returning while writing should focus a non-input');
            const subject = by('c-subject');
            subject.focus();
            subject.setSelectionRange(2, 4);
            stream('Done', true);
            sendBlocked();
            expect(subject === document.activeElement && subject.selectionStart === 2 && subject.selectionEnd === 4,
                   'completion replaced the field or lost typing selection');
            subject.blur();
            mail.focus();
            expect(writer().contains(document.activeElement) && document.activeElement.tagName !== 'INPUT',
                   'returning in review should focus a non-input');
            mail.fullscreen(true);
            by('search').focus();
            expect(document.activeElement === by('search'), 'fixture did not focus search');
            mail.focus();
            expect(document.activeElement === by('search'), 'pane focus interrupted search');
            mail.fullscreen(false);

            const prompt = by('w-input');
            prompt.focus();
            prompt.value = 'Make it concise';
            prompt.setSelectionRange(2, 5);
            mail.focus();
            expect(prompt === document.activeElement && prompt.selectionStart === 2 && prompt.selectionEnd === 5,
                   'pane focus interrupted deliberate tuning');
            press('Enter', prompt, {metaKey:true});
            expect(prompt === document.activeElement, 'modified Enter activated the review prompt');
            noSend();
            press('Enter');
            expect(requests.some(r => r.type === 'ai' && r.text === 'Make it concise' && r.body === 'Done'),
                   'the review prompt did not request changes');
            stream('Tuned', true);
            const keep = button('keep');
            keep.scrollIntoView({block:'center'});
            await tick();
            const r = keep.getBoundingClientRect(), x = r.x + r.width / 2, y = r.y + r.height / 2;
            expect(keep.contains(document.elementFromPoint(x, y)), 'Keep failed initial hit test');
            thread([...messages, {...messages.at(-1), id:25, seen:false}]);
            await tick();
            expect(button('keep') === keep && keep.contains(document.elementFromPoint(x, y)),
                   'thread refresh moved or replaced the Keep hit target');
            expect(press('Enter', by('c-later')) && !!button('keep'), 'Enter hijacked another control');
            expect(press('Enter', document.body, {shiftKey:true}) && !!button('keep'), 'Shift-Enter kept the reply');
            expect(!press('Enter', document.body) && !by('writer'), 'Enter outside input did not Keep');
            expect(by('c-body').innerText.trim() === 'Generated reply', 'Keep did not insert generated HTML');
            expect(document.execCommand('undo') && by('c-body').innerText.trim() === 'Original notes',
                   'native WebKit undo did not restore the original notes');

            ask();
            stream('Another reply', true);
            expect(!press('Escape', document.body) && by('c-body').innerText.trim() === 'Original notes',
                   'Escape outside the composer did not discard just the review');
            expect(!press('Escape', document.body, {repeat:true}) && !!writer(),
                   'repeated Escape closed the outer composer');
            ask();
            stream(linkedText, true, linkedHtml);
            expect(linkOf(by('w-draft')) === href && !by('w-draft').querySelector('.caret'),
                   'review did not preserve the anchor and remove the caret');
            const heldKeep = button('keep'), keepHit = keepButton();
            const keepRect = heldKeep.getBoundingClientRect();
            const keepPoint = {clientX:keepRect.x + keepRect.width / 2, clientY:keepRect.y + keepRect.height / 2};
            pointer(keepHit, 'pointerdown', keepPoint);
            const drop = new DataTransfer();
            drop.items.add(new File(['drop'], 'drop.txt', {type:'text/plain'}));
            await new Promise(resolve => {
                const observer = new MutationObserver(() => {
                    if (!by('c-files')?.textContent.includes('drop.txt')) return;
                    observer.disconnect();
                    resolve();
                });
                observer.observe(detail, {childList:true, subtree:true});
                writer().dispatchEvent(new DragEvent('drop', {dataTransfer:drop, bubbles:true, cancelable:true}));
            });
            expect(button('keep') === heldKeep, 'dropped file replaced pressed Keep');
            by('c-files').querySelector('[data-rm]').click();
            expect(button('keep') === heldKeep && !by('c-files').children.length,
                   'removing a file replaced pressed Keep or left a chip');
            expect(heldKeep.contains(document.elementFromPoint(keepPoint.clientX, keepPoint.clientY)),
                   'attachment changes moved pressed Keep');
            pointer(keepHit, 'pointerup', keepPoint);
            keepHit.click();
            expect(!by('writer') && linkOf(by('c-body')) === href, 'Keep click did not preserve the link');
            const saved = requests.filter(r => r.type === 'save_draft').at(-1).draft;
            expect(htmlLink(saved.body) === href, 'link was lost in the saved draft');
            ask();
            const refinement = requests.filter(r => r.type === 'ai').at(-1);
            expect(htmlLink(refinement.body) === href, 'link was lost when refining the kept draft');
            stream('Restored fixture body', true);
            keepButton().click();

            ask();
            stream('Source for tune', true);
            document.querySelector('[data-tune]').click();
            expect(requests.some(r => r.type === 'ai' && r.text === 'Make it shorter' && r.body === 'Source for tune'),
                   'tune button did not start another generation');
            stream('Short', true);
            function frameKey(key, repeat = false) {
                const frame = document.querySelector('iframe.mail');
                frame.scrollIntoView({block:'center'});
                const messageBody = frame.contentDocument.body;
                messageBody.tabIndex = -1;
                messageBody.focus();
                expect(document.activeElement === frame, 'fixture did not focus the message frame');
                mail.key({key, shift:false, repeat});
            }
            frameKey('Escape');
            expect(!by('writer') && by('c-body').innerText.trim() === 'Generated reply', 'message Escape did not discard review');
            ask();
            stream('Frame Keep', true);
            frameKey('Enter', true);
            expect(!!button('keep'), 'repeated message Enter kept the review');
            frameKey('Enter');
            expect(!by('writer') && by('c-body').innerText.trim() === 'Generated reply', 'message Enter did not Keep');
            ask();
            const stopped = draftRequest().request_id;
            const heldStop = button('close');
            const heldRect = heldStop.getBoundingClientRect();
            const point = {clientX:heldRect.x + heldRect.width / 2, clientY:heldRect.y + heldRect.height / 2};
            const longReview = '<p>Long reply</p>'.repeat(80);
            const height = by('w-draft').getBoundingClientRect().height;
            pointer(heldStop, 'pointerdown', point);
            stream('Long reply', true, longReview);
            mail.files(key, [{name:'picked.txt', mime:'text/plain', data:'dGVzdA=='}]);
            expect(by('c-files').textContent.includes('picked.txt'), 'picked file did not appear');
            expect(button('close') === heldStop && !button('keep') &&
                   heldStop.contains(document.elementFromPoint(point.clientX, point.clientY)),
                   'completion replaced or moved the pressed Stop button');
            pointer(heldStop, 'pointerup', point);
            expect(!by('writer'), 'releasing Stop after completion did not discard the suggestion');
            noSend();
            ask();
            const current = draftRequest().request_id;
            expect(typeof stopped === 'string' && stopped.length && typeof current === 'string' &&
                   current.length && current !== stopped, 'missing or recycled request ID');
            mail.draftStream({key, request_id:stopped, text:'stale success', html:'<p>stale success</p>', done:true});
            mail.draftFailed({key, request_id:stopped, message:'stale failure'});
            mail.draftStream({key, text:'uncorrelated', done:true});
            mail.draftFailed({key, message:'uncorrelated failure'});
            expect(!button('keep') && !button('retry') && !by('w-draft').textContent.includes('stale'),
                   'stale or uncorrelated result replaced the current generation');

            pointer(button('close'), 'pointerdown', point);
            stream('Long reply', true, longReview);
            pointer(document.body, 'pointercancel', point);
            const longPreview = by('w-draft');
            expect(!!button('keep') && longPreview.getBoundingClientRect().height === height &&
                   longPreview.scrollHeight > longPreview.clientHeight, 'cancel did not reveal a fixed, scrollable review');
            longPreview.scrollTop = longPreview.scrollHeight;
            expect(longPreview.scrollTop > 0, 'long review did not scroll');
            press('Escape', document.body);
            ask();
            pointer(button('close'), 'pointerdown', point);
            stream('Released outside', true);
            pointer(document.body, 'pointerup', {clientX:0, clientY:0});
            expect(!!button('keep'), 'releasing outside Stop discarded review');
            press('Escape', document.body);
            ask();
            mail.draftFailed({key, request_id:draftRequest().request_id, message:'current failure'});
            expect(!!button('retry') && by('writer').textContent.includes('current failure'),
                   'matching failure did not reach the current writer');
            press('Escape', document.body);
            ask();
            const cancelId = draftRequest().request_id;
            button('close').click();
            expect(!by('writer') && requests.some(r => r.type === 'draft_stop' && r.key === key &&
                   r.request_id === cancelId), 'Stop click did not cancel the matching request');
            ask();
            stream('Final review', true);
            const search = by('search');
            search.value = 'fixture query';
            search.focus();
            expect(!press('Enter', search) &&
                   requests.filter(r => r.type === 'search' && r.query === search.value && r.server).length === 1 &&
                   !!button('keep'), 'Search Enter did not submit once while AI review was open');
            press('Enter', document.body);
            expect(!by('c-send').disabled && !by('c-later').disabled && !by('c-error').textContent,
                   'Keep did not re-enable sending');
            press('Enter', by('c-body'), {metaKey:true});
            press('Enter', document.body, {metaKey:true, repeat:true});
            expect(sends().length === 1 && sends()[0].draft.body.includes('Generated reply') &&
                   !sends()[0].draft.body.includes('Original notes'), 'Send did not use the kept draft exactly once');
            return true;

            function keepButton() {
                const b = button('keep');
                b.scrollIntoView({block:'nearest'});
                const r = b.getBoundingClientRect();
                const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
                expect(b.contains(hit), 'Keep click did not hit its button');
                return hit;
            }
            """, arguments: [:], in: nil, in: .page) { result in
            switch result {
            case .success(let value) where value as? Bool == true: exit(0)
            default:
                fputs("Mail writer fixture failed: \(result)\n", stderr)
                exit(1)
            }
        }
    }
}

let check = Check()
view.navigationDelegate = check
let html = String(decoding: FileHandle.standardInput.readDataToEndOfFile(), as: UTF8.self)
view.loadHTMLString(html, baseURL: nil)
RunLoop.main.run(until: Date(timeIntervalSinceNow: 15))
fatalError("Timed out testing mail writer")
