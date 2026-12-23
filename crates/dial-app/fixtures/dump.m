// Temporary: writes down what a running app's menus are made of.
#import <Cocoa/Cocoa.h>
#import <objc/runtime.h>
static NSString *kin(id o) {
  NSMutableArray *a = [NSMutableArray array];
  for (Class c = object_getClass(o); c && c != NSObject.class; c = class_getSuperclass(c)) [a addObject:NSStringFromClass(c)];
  return [a componentsJoinedByString:@" < "];
}
static void popups(NSView *v, FILE *f) {
  if ([v isKindOfClass:NSPopUpButton.class]) {
    NSPopUpButton *b = (id)v; NSPopUpButtonCell *c = b.cell;
    fprintf(f, "popup %s frame=%s size=%ld font=%s fit=%s edge=%ld arrow=%ld alters=%d uses=%d item=%s cellmenu=%p semantic=%ld\n", kin(b).UTF8String, NSStringFromRect(b.frame).UTF8String, (long)b.controlSize,
      b.font.description.UTF8String, NSStringFromSize(b.intrinsicContentSize).UTF8String, (long)b.preferredEdge, (long)c.arrowPosition, c.altersStateOfSelectedItem, c.usesItemFromMenu, c.menuItem.description.UTF8String, b.menu, (long)b.userInterfaceLayoutDirection);
  }
  for (NSView *s in v.subviews) popups(s, f);
}
static void show(NSMenu *m, const char *when) {
  FILE *f = fopen(getenv("DIAL_DUMP"), "a");
  fprintf(f, "==== %s %s %p size=%s min=%g font=%s state=%d auto=%d delegate=%s\n", when, kin(m).UTF8String, m, NSStringFromSize(m.size).UTF8String, m.minimumWidth, m.font.description.UTF8String,
    m.showsStateColumn, m.autoenablesItems, kin(m.delegate).UTF8String);
  for (NSMenuItem *i in m.itemArray)
    fprintf(f, "  %s title=[%s] attributed=[%s] image=%s indent=%ld key=[%s] mask=%lx view=%s hidden=%d state=%ld on=%s alt=%d tip=%s sub=%s badge=%d enabled=%d\n", kin(i).UTF8String, i.title.UTF8String, i.attributedTitle.description.UTF8String, i.image.description.UTF8String,
      (long)i.indentationLevel, i.keyEquivalent.UTF8String, (unsigned long)i.keyEquivalentModifierMask, kin(i.view).UTF8String, i.hidden, (long)i.state, i.onStateImage.description.UTF8String, i.alternate, i.toolTip.UTF8String, i.submenu.description.UTF8String, i.badge != nil, i.enabled);
  for (NSWindow *w in NSApp.windows) { if (w.toolbar) popups(w.contentView.superview, f); fprintf(f, "window %s %s\n", kin(w).UTF8String, NSStringFromRect(w.frame).UTF8String); }
  fclose(f);
}
__attribute__((constructor)) static void start(void) {
  [NSNotificationCenter.defaultCenter addObserverForName:NSMenuDidBeginTrackingNotification object:nil queue:nil usingBlock:^(NSNotification *n) {
    NSMenu *m = n.object; show(m, "begins");
    NSTimer *t = [NSTimer timerWithTimeInterval:0.7 repeats:NO block:^(NSTimer *_) { show(m, "open"); }];
    [NSRunLoop.currentRunLoop addTimer:t forMode:NSRunLoopCommonModes];
  }];
}
