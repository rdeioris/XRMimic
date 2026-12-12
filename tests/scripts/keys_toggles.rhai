// Checks: toggle keys pressed through press(): H puts hands on and off, P
// takes the headset off and on.
// app: probe
import "lib/probe" as probe;
probe::start();
press("h");
frames(3);
expect(state().session.hands, "H: hands");
press("h");
frames(3);
expect(!state().session.hands, "H again: controllers");
press("p");
frames(3);
expect(!state().session.user.present && state().session.state == "VISIBLE", "P: off the head");
press("p");
frames(3);
expect(state().session.user.present && state().session.state == "FOCUSED", "P: back on");
