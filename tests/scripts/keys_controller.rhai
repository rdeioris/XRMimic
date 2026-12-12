// Checks: the keyboard's controller keys drive the active hand (F trigger,
// G squeeze); Tab and active_hand() switch hands.
// app: probe
import "lib/probe" as probe;
probe::start();
expect(state().session.user.active_hand == "right", "the right hand is active");
key("f", true);
frames(2);
expect(probe::cell("right", "trigger")[0] == 250, "F pulls the right trigger: " + probe::cell("right", "trigger"));
key("f", false);
press("tab");
frames(1);
expect(state().session.user.active_hand == "left", "Tab: the left hand");
key("g", true);
frames(2);
expect(probe::cell("left", "squeeze")[0] == 250, "G squeezes the left: " + probe::cell("left", "squeeze"));
expect(probe::cell("right", "squeeze")[0] == 0, "not the right");
key("g", false);
active_hand("right");
frames(1);
expect(state().session.user.active_hand == "right", "active_hand(\"right\")");
