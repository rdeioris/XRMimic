// Checks: the window's views and panels (Windows): Centre, Reproject, the
// lens mask, the side panel, its tabs and the help, each in state() and in the
// window's picture.
// app: probe
// platform: windows
import "lib/probe" as probe;
probe::start();
let w = state().session.window;
expect(w.window && w.hidden && w.panel && w.mask, "a hidden window with its panel and lens mask: " + w);
// Centre: one view from between the eyes, so the picture is narrower.
views(#{centre: true});
frames(2);
let c = state().session.window;
expect(c.centre, "centre view");
expect(c.picture[2] / c.picture[3] < 0.75 * w.picture[2] / w.picture[3], "one picture, not two side by side: " + w.picture + " -> " + c.picture);
views(#{centre: false, reproject: true, mask: false});
frames(2);
w = state().session.window;
expect(w.reproject && !w.mask, "reproject on, mask off");
// Without the lens mask the eye's corner is the app's background, not black.
let corner = window_pixel((w.picture[0] + 3.0).to_int(), (w.picture[1] + 3.0).to_int());
expect(corner[2] > corner[0] + 10, "the app's dark blue in the corner: " + corner);
views(#{reproject: false, mask: true});
window(#{panel: false});
frames(2);
let wide = state().session.window;
expect(!wide.panel && wide.picture[2] > w.picture[2], "no panel: a bigger picture: " + wide.picture);
window(#{tab: "calls"});
expect(state().session.window.panel && state().session.window.tab == "calls", "the Calls tab (it opens the panel)");
window(#{help: true});
expect(state().session.window.help, "the help");
window(#{help: false, tab: "input"});
let msg = "";
try { window(#{tab: "nonsense"}); } catch (e) { msg = e.to_string(); }
expect(msg.contains("nonsense"), "an unknown tab: " + msg);
