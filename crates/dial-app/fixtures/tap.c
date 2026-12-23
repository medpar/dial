// Clicks or scrolls at a place on the screen:  tap <x> <y> [right|move|wheel [hundreds of points]]
//   clang -framework ApplicationServices tap.c -o tap
#include <ApplicationServices/ApplicationServices.h>
#include <string.h>
#include <unistd.h>

static void post(CGEventType type, CGPoint at, CGMouseButton button) {
  CGEventRef e = CGEventCreateMouseEvent(NULL, type, at, button);
  CGEventPost(kCGHIDEventTap, e);
  CFRelease(e);
  usleep(80000);
}

int main(int argc, char **argv) {
  if (argc < 3) return 1;
  CGPoint at = CGPointMake(atof(argv[1]), atof(argv[2]));
  const char *how = argc > 3 ? argv[3] : "";
  int right = !strcmp(how, "right");
  CGMouseButton button = right ? kCGMouseButtonRight : kCGMouseButtonLeft;
  post(kCGEventMouseMoved, at, button);
  if (!strcmp(how, "move")) return 0;
  if (!strcmp(how, "wheel")) {
    int n = argc > 4 ? atoi(argv[4]) : 9;
    for (int i = 0; i < n; i++) {
      CGEventRef e = CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitPixel, 1, -100);
      CGEventPost(kCGHIDEventTap, e);
      CFRelease(e);
      usleep(30000);
    }
    return 0;
  }
  post(right ? kCGEventRightMouseDown : kCGEventLeftMouseDown, at, button);
  post(right ? kCGEventRightMouseUp : kCGEventLeftMouseUp, at, button);
  return 0;
}
