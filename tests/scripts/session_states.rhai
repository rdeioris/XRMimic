// Checks: the session goes IDLE, READY, SYNCHRONIZED, VISIBLE, FOCUSED, and
// the app sees FOCUSED (its session cell).
// app: probe
import "lib/probe" as probe;
probe::start();
expect(state().session.state == "FOCUSED", "the session is FOCUSED");
expect(states() == ["IDLE", "READY", "SYNCHRONIZED", "VISIBLE", "FOCUSED"],
       "the states in order: " + states());
let s = probe::cell("left", "session");
expect(s[0] == 250 && s[1] == 250, "the app reads FOCUSED (and visible): " + s);
expect(state().session.running, "the session runs");
expect(state().session.app == "XRMimic probe", "the app's name: " + state().session.app);
