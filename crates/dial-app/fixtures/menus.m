// Temporary: what a toolbar's menu button does with its first item.
#import <Cocoa/Cocoa.h>
@interface D : NSObject <NSToolbarDelegate, NSMenuDelegate>
@property NSWindow *w; @property NSMutableDictionary *all;
@end
static void dump(NSString *what, NSMenu *m) {
  NSMutableString *s = [NSMutableString stringWithFormat:@"%@ %@:", m.title, what];
  for (NSMenuItem *i in m.itemArray) [s appendFormat:@" [%@%@]", i.title, i.hidden ? @" hidden" : @""];
  printf("%s\n", s.UTF8String); fflush(stdout);
}
@implementation D
- (NSArray *)ids { return @[@"A", @"B", @"C", @"D", @"E"]; }
- (NSArray *)toolbarDefaultItemIdentifiers:(NSToolbar *)t { return self.ids; }
- (NSArray *)toolbarAllowedItemIdentifiers:(NSToolbar *)t { return self.ids; }
- (void)fill:(NSMenu *)m { for (NSString *s in @[@"One", @"Two", @"Three"]) [m addItemWithTitle:s action:@selector(x) keyEquivalent:@""].target = self; }
- (void)x {}
- (NSToolbarItem *)toolbar:(NSToolbar *)t itemForItemIdentifier:(NSString *)id willBeInsertedIntoToolbar:(BOOL)f {
  if (self.all[id]) return self.all[id];
  NSMenuToolbarItem *i = [[NSMenuToolbarItem alloc] initWithItemIdentifier:id];
  i.image = [NSImage imageWithSystemSymbolName:[NSString stringWithFormat:@"%@.circle", id.lowercaseString] accessibilityDescription:id];
  NSMenu *m = [[NSMenu alloc] initWithTitle:id]; m.autoenablesItems = NO;
  if ([@[@"B", @"C", @"E"] containsObject:id]) { NSMenuItem *p = [NSMenuItem new]; p.title = @"First"; p.hidden = [id isEqual:@"C"]; [m addItem:p]; }
  if ([@[@"D", @"E"] containsObject:id]) [self fill:m]; else m.delegate = self;
  i.menu = m; self.all[id] = i; dump(@"set", i.menu);
  return i;
}
- (void)menuNeedsUpdate:(NSMenu *)m {
  dump(@"needs update", m);
  NSInteger keep = [m.title isEqual:@"A"] ? 0 : 1;
  while (m.numberOfItems > keep) [m removeItemAtIndex:keep];
  [self fill:m]; dump(@"filled", m);
}
- (void)menuWillOpen:(NSMenu *)m { dump(@"will open", m); }
- (void)menuDidClose:(NSMenu *)m { dump(@"closed", m); }
@end
int main(void) { @autoreleasepool {
  NSApplication *a = NSApplication.sharedApplication; a.activationPolicy = NSApplicationActivationPolicyRegular;
  D *d = [D new]; d.all = [NSMutableDictionary new];
  NSWindow *w = [[NSWindow alloc] initWithContentRect:NSMakeRect(100, 300, 600, 400) styleMask:15 backing:2 defer:NO];
  NSToolbar *t = [[NSToolbar alloc] initWithIdentifier:@"x"]; t.delegate = d; t.displayMode = NSToolbarDisplayModeIconOnly; w.toolbar = t; w.titleVisibility = NSWindowTitleHidden;
  d.w = w; [w makeKeyAndOrderFront:nil]; [a activateIgnoringOtherApps:YES];
  [NSTimer scheduledTimerWithTimeInterval:2 repeats:NO block:^(NSTimer *x) {
    for (NSString *k in d.ids) { NSToolbarItem *i = d.all[k]; NSView *v = [i valueForKey:@"_view"] ?: i.view; NSRect r = v ? [w convertRectToScreen:[v convertRect:v.bounds toView:nil]] : NSZeroRect;
      printf("at %s %g %g\n", k.UTF8String, NSMidX(r), 900 - NSMidY(r)); } fflush(stdout); }];
  [a run]; } return 0; }
