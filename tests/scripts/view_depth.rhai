// Checks: the Depth view: the window shows the app's depth (its top half 1 m
// away, nearer and brighter than its bottom half at 4 m); on Linux too.
// app: probe
import "lib/probe" as probe;
probe::start();
views(#{depth: true});
frames(2);
expect(state().session.window.depth, "the Depth view is on");
let top = probe::window_at(0.1, 0.25);
let bottom = probe::window_at(0.1, 0.75);
expect(top[0] == top[1] && top[1] == top[2], "grey: " + top);
expect(top[0] > bottom[0] + 40, "nearer is brighter: " + top + " over " + bottom);
views(#{depth: false});
frames(2);
expect(!state().session.window.depth, "off again");
expect(probe::window_at(0.1, 0.25) != top, "colour again");
