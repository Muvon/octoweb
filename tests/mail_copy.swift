// Run with cargo test mail_copy_reader -- --ignored. No real mail or system clipboard.
import AppKit
import WebKit

let app = NSApplication.shared
let config = WKWebViewConfiguration()
config.websiteDataStore = .nonPersistent()
config.userContentController.addUserScript(WKUserScript(source: """
    window.sent = [];
    window.ipc = {postMessage: raw => sent.push(JSON.parse(raw))};
    """, injectionTime: .atDocumentStart, forMainFrameOnly: true))
let view = WKWebView(frame: NSRect(x: 0, y: 0, width: 360, height: 720), configuration: config)

final class Check: NSObject, WKNavigationDelegate {
    func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
        view.evaluateJavaScript(#"""
            const mail = __mail, $ = sel => document.querySelector(sel);
            const check = (ok, why) => { if (!ok) throw Error(why); };
            const btn = scope => $('[data-copy="' + scope + '"]');
            const copies = () => sent.filter(m => m.type === 'copy_mail');
            const last = () => copies().at(-1);
            const press = (key, target = document.body, opts = {}) => target.dispatchEvent(
                new KeyboardEvent('keydown', {key, bubbles:true, cancelable:true, ...opts}));
            const m = {id:1, from:{name:'First',addr:'a@x.test'}, to:[{addr:'to@x.test'}],
                cc:[{addr:'cc@x.test'}], date:1700000000, subject:'Test', seen:true, body_loaded:true,
                text:'Line 1\r\n> quoted\n'+'q'.repeat(9000), attachments:[{name:'file.pdf',size:2048}]};
            const second = {...m, id:2, text:null, html:'<style>BAD</style><p>A &amp; B<br>Line 2</p><a href="https://x.test/doc">Doc</a>'};
            const third = {...m, id:3, text:'Latest', html:'<a href="https://x.test/other">Other</a>'};
            const thread = (...messages) => mail.thread({account:'a',thread:'t',messages});
            mail.setup({ws:'work', accounts:[{key:'a'}], block_images:true});
            mail.open('a','t',false);
            check(btn('thread').disabled, 'pending thread');
            thread(m,second,{...third,body_loaded:false});
            check(btn('thread').disabled && btn(2).disabled && !btn(0).disabled,'partial thread');
            press('Y'); check(!copies().length,'no partial transcript');
            thread(m,second,third);
            btn(1).click();
            check(btn(1).closest('.collapsed') && !last().thread,'collapsed copy expanded or wrong scope');
            check(last().text.includes('A & B\nLine 2\nDoc (https://x.test/doc)') && !/BAD|Latest/.test(last().text),'HTML body or scope');
            btn(0).click(); const first = last().text;
            check(first.startsWith('From: First <a@x.test>\nTo: to@x.test\nCc: cc@x.test\nDate: ') &&
                first.includes('Line 1\n> quoted\n'+'q'.repeat(9000)) && first.includes('file.pdf'),'headers, quotes, length or attachment');
            press('y',btn(0)); check(last().text === first,'focused copy');
            press('y'); check(last().text.includes('Latest') && last().text.includes('https://x.test/other'),'latest copy');
            btn('thread').click(); const all = last().text;
            check(last().thread && last().ws === 'work' && all.startsWith(first) &&
                all.indexOf('A & B') > first.length && all.indexOf('Latest') > all.indexOf('A & B'),'thread order');
            press('Y'); check(last().text === all,'conversation shortcut');
            const n = copies().length;
            check(press('c',document.body,{metaKey:true}) && copies().length === n,'native copy intercepted');
            mail.copied(false,false); check($('#copy-status').textContent.includes('Try again'),'failure feedback');
            mail.copied(true,true); check($('#copy-status').textContent === 'Conversation copied','success feedback');
            const fits = () => [...document.querySelectorAll('[data-copy]')].every(b => {
                const r = b.getBoundingClientRect(), time = b.previousElementSibling;
                return r.width >= 24 && r.height >= 24 && r.left >= 0 && r.right <= innerWidth
                    && (!time?.matches('.time') || time.getBoundingClientRect().right <= r.left);
            });
            check(fits(),'docked bounds');
            true
            """#) { _, error in
            if let error = error { fatalError(String(describing: error)) }
            view.frame.size.width = 1000
            view.evaluateJavaScript("""
                mail.fullscreen(true); check(fits(),'fullscreen bounds'); btn('thread').click();
                check(last().text === all, 'fullscreen copy'); thread(); check(!btn('thread'),'empty thread');
                JSON.stringify([copies().find(m => !m.thread), last()])
                """) { result, error in
                if let error = error { fatalError(String(describing: error)) }
                guard let frames = result as? String else { fatalError("Missing IPC frames") }
                FileHandle.standardOutput.write(Data(frames.utf8))
                exit(0)
            }
        }
    }
}
let check = Check()
view.navigationDelegate = check
view.loadHTMLString(String(decoding: FileHandle.standardInput.readDataToEndOfFile(), as: UTF8.self), baseURL: nil)
RunLoop.main.run(until: Date(timeIntervalSinceNow: 20))
fatalError("Timed out checking mail copy")
