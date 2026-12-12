// Checks: the thumbstick's axes, click and touch reach the app.
// app: probe
import "lib/probe" as probe;
probe::start();
expect(probe::reads("left", "stick", [125, 125, 0]), "centred: " + probe::cell("left", "stick"));
controller("left", #{thumbstick: [0.5, -1.0]});
frames(2);
expect(probe::reads("left", "stick", [probe::axis(0.5), probe::axis(-1.0), 0]), "x 0.5, y -1: " + probe::cell("left", "stick"));
controller("left", #{stick: [0.0, 0.0], thumbstick_click: true, thumbstick_touch: true});
frames(2);
expect(probe::reads("left", "stick", [125, 125, 250]), "clicked: " + probe::cell("left", "stick"));
expect(probe::cell("left", "touches")[0] == 250, "touched: " + probe::cell("left", "touches"));
