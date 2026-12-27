// Checks: Chrome starts an immersive-vr session on the web probe (through
// DevTools, a user gesture in the page) and it reaches FOCUSED; the page sees
// it visible, two views, two tracked-pointer controllers, and draws a frame
// for each frame the script lets through.
// app: chrome
// page-expect: webprobe.sessions === 1 && webprobe.state === 'running'
import "lib/webprobe" as web;
web::start();
let seen = states();
expect(seen == ["IDLE", "READY", "SYNCHRONIZED", "VISIBLE", "FOCUSED"], "the states: " + seen);
expect(state().session.app.contains("Chrome"), "the app is Chrome: " + state().session.app);
for eye in ["left", "right"] {
    let s = web::rgb(eye, "session");
    expect(s[0] == 250 && s[1] == 0, eye + ": the page reads visible: " + s);
    expect(web::reads(eye, "views", [100, 94, 126]), eye + ": two views, 94 degrees, 63 mm apart: " + web::rgb(eye, "views"));
    expect(web::reads(eye, "profile", [web::profile_code("oculus-touch-v3"), 250, 100]), eye + ": Quest 2's Touch, tracked-pointer, two sources: " + web::rgb(eye, "profile"));
    // (visibilitychange, channel 0, depends on when the page gets its listener.)
    let e = web::rgb(eye, "events");
    expect(e[1] == 25 && e[2] == 50, eye + ": one inputsourceschange, one session: " + e);
}
let before = web::rgb("left", "session")[2];
frames(10);
expect(web::rgb("left", "session")[2] == before + 10, "ten frames drawn: " + before + " -> " + web::rgb("left", "session")[2]);
expect(eye_size() == [1832, 1920], "Quest 2's eye size: " + eye_size());
