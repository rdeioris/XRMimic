// Checks: session() holds the session back as a headset does: hidden
// (SYNCHRONIZED), then standby (STOPPING, and IDLE once the app ended it, not
// READY until it is lifted), and the app comes back to FOCUSED by itself.
// app: probe
import "lib/probe" as probe;
probe::start();
session("SYNCHRONIZED");
frames(3);
expect(state().session.state == "SYNCHRONIZED", "hidden: " + state().session.state);
session("IDLE");
expect(wait_state("IDLE", 5000), "standby: the app ended its session");
sleep(200);
expect(state().session.state == "IDLE" && !state().session.running, "it stays so: " + state().session.state);
session("FOCUSED");
expect(wait_state("FOCUSED", 5000), "awake: focused again");
expect(states() == ["IDLE", "READY", "SYNCHRONIZED", "VISIBLE", "FOCUSED", "VISIBLE", "SYNCHRONIZED", "STOPPING",
                    "IDLE", "READY", "SYNCHRONIZED", "VISIBLE", "FOCUSED"], "the states in order: " + states());
frames(2);
expect(probe::cell("left", "session")[0] == 250, "the app reads FOCUSED: " + probe::cell("left", "session"));
