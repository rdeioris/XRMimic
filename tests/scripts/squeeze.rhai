// Checks: the squeeze (grip) value reaches the app, on each hand.
// app: probe
import "lib/probe" as probe;
probe::start();
controller("left", #{squeeze: 0.5});
controller("right", #{grip: 0.2});
frames(2);
expect(probe::reads("left", "squeeze", [probe::unit(0.5), 0, 0]), "left squeeze 0.5: " + probe::cell("left", "squeeze"));
expect(probe::reads("right", "squeeze", [probe::unit(0.2), 0, 0]), "right squeeze 0.2 (\"grip\"): " + probe::cell("right", "squeeze"));
