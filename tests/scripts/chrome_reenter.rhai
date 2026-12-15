// Checks: closing the headset (close()) ends the page's session ('end');
// the page enters VR again (the runner's user gesture) and a second session
// reaches FOCUSED, with the controllers of a preset chosen in between
// (controllers apply at the next session).
// app: chrome
// restart: 1
// page-expect: webprobe.sessions === 2 && webprobe.events.end === 1 && webprobe.state === 'running'
import "lib/webprobe" as web;
web::start();
expect(web::rgb("left", "events")[2] == 50, "session 1: " + web::rgb("left", "events"));
device("index");
frames(2);
expect(web::rgb("left", "profile")[0] == web::profile_code("oculus-touch-v3"), "still Touch in this session: " + web::rgb("left", "profile"));
close();
expect(wait_state("EXITING", 5000), "the first session exits");
require(wait_state("FOCUSED", 30000), "a second session is focused");
frames(3);
expect(web::rgb("left", "events")[2] == 100, "the page's second session: " + web::rgb("left", "events"));
expect(web::rgb("left", "profile")[0] == web::profile_code("valve-index"), "the Index's controllers now: " + web::rgb("left", "profile"));
expect(states() == ["IDLE", "READY", "SYNCHRONIZED", "VISIBLE", "FOCUSED"], "its states from the start: " + states());
