// Checks: the window's picture: capture_window() writes it, window_pixel()
// reads it, and the app's picture is where state() says (on Linux, without a
// window, the eyes side by side).
// app: probe
// file: window.png
import "lib/probe" as probe;
probe::start();
let size = window_size();
expect(size[0] >= 512 && size[1] >= 256, "a window picture: " + size);
controller("left", #{thumbrest_touch: true});
frames(2);
// The left eye's thumbrest cell is at (96, 96) of 256 x 256; the left eye is
// the left half of the window's picture.
let p = probe::window_at(96.0 / 512.0, 96.0 / 256.0);
expect(p[0] > 180 && p[1] < 60 && p[2] < 60, "the left thumbrest cell, red, in the window: " + p);
let path = capture_window("window.png");
expect(path.ends_with("window.png"), "written: " + path);
