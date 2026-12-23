// Temporary: writes down what a running app's toolbar is made of.
#import <Cocoa/Cocoa.h>
#import <objc/runtime.h>
static NSString *kin(id o) {
  NSMutableArray *a = [NSMutableArray array];
  for (Class c = object_getClass(o); c && c != NSObject.class; c = class_getSuperclass(c)) [a addObject:NSStringFromClass(c)];
  return [a componentsJoinedByString:@" < "];
}
static void walk(NSView *v, int depth, FILE *f) {
  fprintf(f, "%*s%s %s", depth * 2, "", NSStringFromClass(object_getClass(v)).UTF8String, NSStringFromRect(v.frame).UTF8String);
  if ([v isKindOfClass:NSControl.class]) fprintf(f, " enabled=%d", ((NSControl *)v).enabled);
  if ([v isKindOfClass:NSButton.class]) {
    NSButton *b = (id)v;
    fprintf(f, " kin=[%s] cell=[%s] bezel=%ld bordered=%d inside=%d tint=%s template=%d image=%s target=%s action=%s modal=%d", kin(b).UTF8String, kin(b.cell).UTF8String,
            (long)b.bezelStyle, b.bordered, b.showsBorderOnlyWhileMouseInside, b.contentTintColor.description.UTF8String, b.image.template,
            b.image.description.UTF8String, kin(b.target).UTF8String, NSStringFromSelector(b.action ?: @selector(init)).UTF8String, b.window.worksWhenModal);
  }
  fprintf(f, "\n");
  for (NSView *s in v.subviews) walk(s, depth + 1, f);
}
static void dump(void) {
  FILE *f = fopen(getenv("DIAL_DUMP"), "a");
  fprintf(f, "==== %s reduceMotion=%d\n", NSDate.date.description.UTF8String, NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion);
  for (NSWindow *w in NSApp.windows) {
    if (!w.visible || !w.toolbar) continue;
    fprintf(f, "window %s key=%d main=%d sheet=%s\n", kin(w).UTF8String, w.keyWindow, w.mainWindow, w.attachedSheet ? kin(w.attachedSheet).UTF8String : "-");
    for (NSToolbarItem *i in w.toolbar.items)
      fprintf(f, "item %s kin=[%s] bordered=%d enabled=%d auto=%d view=%s target=%s action=%s image=%s size=%s menu=%s\n", i.itemIdentifier.UTF8String, kin(i).UTF8String, i.bordered, i.enabled,
              i.autovalidates, i.view ? kin(i.view).UTF8String : "-", kin(i.target).UTF8String, i.action ? NSStringFromSelector(i.action).UTF8String : "-",
              i.image.description.UTF8String, NSStringFromSize(i.image.size).UTF8String, [i respondsToSelector:@selector(menu)] ? "yes" : "no");
    for (NSView *v in w.contentView.superview.subviews)
      if ([NSStringFromClass(v.class) containsString:@"Titlebar"]) walk(v, 0, f);
  }
  fclose(f);
}
__attribute__((constructor)) static void start(void) {
  for (int n = 1; n < 12; n++)
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, n * 3 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{ @try { dump(); } @catch (NSException *e) { NSLog(@"%@", e); } });
}
