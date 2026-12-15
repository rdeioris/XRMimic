// Checks: WebXR layers. The page asks for 'layers'; Chrome 158 on Windows
// does not grant it, so the page draws through an XRWebGLLayer and the
// headset window shows its picture. Where it is granted, the page adds a quad
// layer (40, 200, 120) straight ahead, which the window composites over the
// picture's middle.
// app: chrome
// features: layers
import "lib/webprobe" as web;
web::start();
let granted = web::rgb("left", "layers")[0] == 250;
log("layers granted: " + granted);
// The window's picture shows the page's cells: the left eye's session cell
// (column 0, row 2 of the left half) reads visible (red).
let w = web::window_at(0.0625, 0.5);
log("window at the left eye's session cell: " + w);
if granted {
    expect(web::reads("left", "layers", [250, 250, 250]), "a quad and a cylinder made: " + web::rgb("left", "layers"));
    let m = web::window_at(0.25, 0.5);
    expect(near([m[0], m[1], m[2]], [40, 200, 120], 8), "the quad straight ahead in the window: " + m);
} else {
    expect(web::reads("left", "layers", [0, 0, 0]), "not granted: " + web::rgb("left", "layers"));
    expect(w[0] > 200 && w[1] < 40, "the page's picture in the window: " + w);
}
