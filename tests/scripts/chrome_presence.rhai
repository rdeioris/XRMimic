// Checks: taking the headset off (presence(false)) makes the session
// VISIBLE, and the page's visibilityState visible-blurred (a
// visibilitychange; Chrome hides the input sources meanwhile); putting it
// back on makes it visible again.
// app: chrome
// page-expect: webprobe.events.visibilitychange >= 2 && webprobe.visibility === 'visible'
import "lib/webprobe" as web;
web::start();
let e0 = web::rgb("left", "events")[0];
presence(false);
frames(3);
expect(state().session.state == "VISIBLE", "off the head: VISIBLE, not " + state().session.state);
let s = web::rgb("left", "session");
expect(s[0] == 0 && s[1] == 250, "the page reads visible-blurred: " + s);
expect(web::rgb("left", "events")[0] == (e0 + 50) % 250, "one visibilitychange: " + web::rgb("left", "events"));
expect(web::rgb("left", "profile")[2] == 0, "no input sources while blurred: " + web::rgb("left", "profile"));
presence(true);
frames(3);
expect(state().session.state == "FOCUSED", "back on: FOCUSED");
let s = web::rgb("left", "session");
expect(s[0] == 250 && s[1] == 0, "the page reads visible: " + s);
expect(web::rgb("left", "events")[0] == (e0 + 100) % 250, "a second visibilitychange: " + web::rgb("left", "events"));
expect(web::rgb("left", "profile")[2] == 100, "two input sources again: " + web::rgb("left", "profile"));
