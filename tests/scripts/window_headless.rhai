// Checks: without a window (Linux, headless) only the Depth view applies; the
// other views and panels fail with a clear message when asked for.
// app: probe
// platform: linux
import "lib/probe" as probe;
probe::start();
let w = state().session.window;
expect(!w.window, "no window: " + w);
for ask in [#{centre: true}, #{reproject: true}, #{mask: true}, #{panel: true}, #{tab: "calls"}, #{help: true}] {
    let msg = "";
    try { window(ask); } catch (e) { msg = e.to_string(); }
    expect(msg.contains("headless"), "" + ask + ": " + msg);
}
// Turning off what is not there is fine.
window(#{panel: false, centre: false});
// The Depth view works (except in a headless xrmimic-server: see view_depth).
if !state().session.window.no_depth {
    views(#{depth: true});
    frames(2);
    expect(state().session.window.depth, "the Depth view works");
}
