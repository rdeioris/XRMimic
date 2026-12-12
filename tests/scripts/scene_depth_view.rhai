// Checks: the scene demo (D3D11 with depth): the Depth view replaces the
// colour picture with grey depth in the window.
// app: scene
// platform: windows
import "lib/probe" as app;
app::start();
frames(5);
let r = state().session.window.picture;
let at = |fx, fy| window_pixel((r[0] + fx * r[2]).to_int(), (r[1] + fy * r[3]).to_int());
let colour = at.call(0.25, 0.75);
views(#{depth: true});
frames(2);
let grey = at.call(0.25, 0.75);
expect(grey[0] == grey[1] && grey[1] == grey[2], "the Depth view is grey: " + grey);
expect(grey != colour, "and not the colour picture: " + colour);
capture_window("depth.png");
