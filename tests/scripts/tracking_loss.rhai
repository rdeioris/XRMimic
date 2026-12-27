// Checks: a controller out of view (hand_hidden) loses its poses and keeps its
// buttons; one switched off (disconnected) also loses its inputs and its
// interaction profile. Both come back.
// app: probe
import "lib/probe" as probe;
probe::start();
let profile = probe::cell("left", "profile")[0];
expect(profile > 0, "the left controller has a profile");
expect(probe::cell("left", "palm")[0] == 250 && probe::cell("right", "palm")[0] == 250, "both palms located");
controller("right", #{hand_hidden: true, trigger: 1.0});
frames(3);
expect(probe::cell("right", "palm")[0] == 0, "out of view: no palm pose");
expect(probe::cell("right", "trigger")[0] == 250, "out of view: the trigger still works: " + probe::cell("right", "trigger"));
expect(probe::cell("left", "palm")[0] == 250, "the left one is still seen");
release("right");
frames(3);
expect(probe::cell("right", "palm")[0] == 250, "back in view");
controller("left", #{disconnected: true, trigger: 1.0});
frames(3);
expect(probe::cell("left", "profile")[0] == 0, "switched off: no profile: " + probe::cell("left", "profile"));
expect(probe::cell("left", "palm")[0] == 0, "switched off: no palm pose");
expect(probe::cell("left", "trigger")[0] == 0, "switched off: no trigger: " + probe::cell("left", "trigger"));
release("left");
frames(3);
expect(probe::cell("left", "profile")[0] == profile, "on again: the same profile: " + probe::cell("left", "profile"));
expect(probe::cell("left", "palm")[0] == 250, "on again: located");
controller("left", #{trigger: 1.0});
frames(3);
expect(probe::cell("left", "trigger")[0] == 250, "on again: the trigger works: " + probe::cell("left", "trigger"));
