// Checks: Chrome gives WebXR no haptics: neither hapticActuators nor a
// vibrationActuator on the controllers' gamepads, so the page (which pulses
// on each select when it can) sends none, and XRMimic gets no vibration.
// app: chrome
// page-expect: webprobe.hands.right.selectstart === 1 && webprobe.hands.right.pulses === 0
import "lib/webprobe" as web;
web::start();
for eye in ["left", "right"] {
    expect(web::rgb(eye, "gamepad")[2] == 0, eye + ": no haptic actuator: " + web::rgb(eye, "gamepad"));
}
controller("right", #{trigger: 1.0});
frames(3);
release("right");
frames(3);
expect(web::reads("right", "select", [25, 25, 25]), "the page saw the select: " + web::rgb("right", "select"));
expect(web::reads("right", "haptics", [0, 0, 0]), "the page sent no pulse: " + web::rgb("right", "haptics"));
expect(haptics("right").count == 0 && haptics("left").count == 0, "XRMimic got no vibration: " + haptics("right"));
