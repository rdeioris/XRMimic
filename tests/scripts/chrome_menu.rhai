// Checks: the left menu button is Chrome's: pressing it ends the immersive
// session from the browser's side (the page gets 'end'; the Gamepad never
// shows it).
// app: chrome
// page-expect: webprobe.events.end === 1 && webprobe.state === 'ended'
import "lib/webprobe" as web;
web::start();
controller("left", #{menu: true});
// Frames go on until Chrome has read the press and ended the session.
let n = 0;
let ended = false;
while n < 100 && !ended {
    try {
        frames(1);
    } catch (e) {
        ended = true;
        log("frames: " + e);
    }
    if state().session == () { ended = true; }
    n += 1;
}
log("after the menu: " + if state().session == () { "no session" } else { state().session.state });
expect(ended, "Chrome ended the session within " + n + " frames");
