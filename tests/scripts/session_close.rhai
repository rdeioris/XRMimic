// Checks: closing the headset (the window's close, close()) takes the
// session through STOPPING to EXITING, and the app ends it.
// app: probe
import "lib/probe" as probe;
probe::start();
close();
expect(wait_state("STOPPING", 5000), "the session is stopping");
expect(wait_state("EXITING", 5000), "the session is exiting");
let seen = states();
expect(seen.len() >= 8, "the states: " + seen);
expect(seen[seen.len() - 1] == "EXITING", "EXITING last: " + seen);
expect(seen.contains("STOPPING") && seen.contains("IDLE"), "STOPPING then IDLE on the way: " + seen);
