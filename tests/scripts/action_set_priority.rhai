// Checks: XR_EXT_active_action_set_priority: in the probe's menu mode (the
// left menu button) its menu set (priority 1) takes the right trigger, and
// the main set's trigger action reads nothing.
// app: probe
import "lib/probe" as probe;
probe::start();
controller("right", #{trigger: 0.6});
frames(2);
expect(probe::cell("right", "trigger")[0] == 150, "normal mode: the main set has the trigger");
expect(probe::reads("right", "menu", [0, 0, 25]), "no menu mode, select 0 (one haptic pulse sent): " + probe::cell("right", "menu"));
controller("left", #{menu: true});
frames(2);
controller("left", #{menu: false});
frames(2);
expect(probe::cell("right", "menu")[0] == 250, "menu mode");
expect(probe::cell("right", "menu")[1] == 150, "the menu set's select reads 0.6: " + probe::cell("right", "menu"));
expect(probe::cell("right", "trigger")[0] == 0, "the main set's trigger loses to the higher priority: " + probe::cell("right", "trigger"));
controller("left", #{menu: true});
frames(2);
controller("left", #{menu: false});
frames(2);
expect(probe::cell("right", "trigger")[0] == 150, "out of menu mode: the main set has it again");
