// Checks: the headset closes and the app starts VR again in the same process
// (a new instance, device and session): the user and the held frames are as
// the first session left them, and its states stay readable.
// app: probe
// env: PROBE_RESTARTS=1
import "lib/probe" as probe;
probe::start();
let first = state().session.handle;
presence(false);
put("left", #{position: [0.2, 1.0, -0.4]});
frames(3);
close();
expect(wait_state("EXITING", 20000), "the first session exits");
require(wait_state("VISIBLE", 30000), "a second session, the headset still off");
let now = state();
expect(now.session.handle != first, "another session: " + first + ", " + now.session.handle);
expect(states() == ["IDLE", "READY", "SYNCHRONIZED", "VISIBLE"], "its states from the start: " + states());
expect(now.last_session.handle == first && now.last_session.states.contains("STOPPING"), "the first one's: " + now.last_session);
expect(now.session.clock.paused, "its frames are held");
expect(now.session.user.controllers[0].put_down, "the left controller is where it was put");
presence(true);
expect(wait_state("FOCUSED", 5000), "put on: focused");
frames(2);
expect(probe::cell("left", "session")[0] == 250, "the app reads FOCUSED: " + probe::cell("left", "session"));
