// Checks: A/B (right), X/Y and menu (left), their touches and the thumbrest
// reach the app.
// app: probe
import "lib/probe" as probe;
probe::start();
controller("right", #{a: true});
controller("left", #{y: true, menu: true});
frames(2);
expect(probe::reads("right", "buttons", [250, 0, 0]), "A: " + probe::cell("right", "buttons"));
expect(probe::reads("left", "buttons", [0, 250, 250]), "Y and menu: " + probe::cell("left", "buttons"));
release("left");
controller("right", #{a: false, b: true});
frames(2);
expect(probe::reads("right", "buttons", [0, 250, 0]), "B: " + probe::cell("right", "buttons"));
controller("left", #{button_lower_touch: true, button_upper_touch: true, thumbrest_touch: true});
frames(2);
expect(probe::reads("left", "touches", [0, 250, 250]), "X and Y touched: " + probe::cell("left", "touches"));
expect(probe::reads("left", "thumbrest", [250, 0, 0]), "thumbrest: " + probe::cell("left", "thumbrest"));
expect(probe::reads("left", "buttons", [0, 0, 0]), "nothing pressed on the left");
