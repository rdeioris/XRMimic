// Checks: a picture asked for before the app ended any frame (right after
// FOCUSED, the clock held) lets the first frame through instead of waiting.
require(wait_state("FOCUSED", 20000), "focused");
let f = frame();
let p = pixel("left", 10, 10);
expect(p.len() == 4, "a pixel: " + p);
expect(frame() >= 1 && frame() <= f + 1, "at most one frame went through: " + f + " -> " + frame());
capture("first.png");
