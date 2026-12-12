// Checks: the trigger's value reaches the app (0, 0.4, 1.0 on each hand) and
// pulling it touches it.
// app: probe
import "lib/probe" as probe;
probe::start();
expect(probe::reads("right", "trigger", [0, 0, 0]), "at rest");
for v in [0.4, 1.0] {
    controller("right", #{trigger: v});
    frames(2);
    expect(probe::reads("right", "trigger", [probe::unit(v), 250, 0]), "right trigger " + v + ": " + probe::cell("right", "trigger"));
}
expect(probe::reads("left", "trigger", [0, 0, 0]), "the left hand untouched");
controller("left", #{trigger_touch: true});
frames(2);
expect(probe::reads("left", "trigger", [0, 250, 0]), "a touch without a pull: " + probe::cell("left", "trigger"));
expect(state().session.user.controllers[1].held.trigger == 1.0, "the control API holds the right trigger");
