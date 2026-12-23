// Stands in for Claude, ChatGPT and Antigravity: notes how it was started and
// ended, and signs in as whoever `sign-in-as` in the home names.
#import <Cocoa/Cocoa.h>
static NSString *home, *who, *dir;
static void note(NSString *s) {
    NSString *l = [s stringByAppendingString:@"\n"];
    FILE *f = fopen([home stringByAppendingString:@"/apps.log"].UTF8String, "a");
    if (f) { fputs(l.UTF8String, f); fclose(f); }
}
@interface D : NSObject <NSApplicationDelegate> @end
@implementation D
- (void)applicationDidBecomeActive:(NSNotification *)n { note([NSString stringWithFormat:@"front %@ %@", who, dir]); }
- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)a { note([NSString stringWithFormat:@"quit %@ %@", who, dir]); return NSTerminateNow; }
@end
int main(int argc, char **argv) {
    @autoreleasepool {
        NSArray *args = NSProcessInfo.processInfo.arguments;
        NSString *exe = args[0]; who = exe.lastPathComponent; home = exe;
        for (int i = 0; i < 5; i++) home = home.stringByDeletingLastPathComponent;
        dir = @"main";
        for (NSString *a in args) if ([a hasPrefix:@"--user-data-dir="]) dir = [a substringFromIndex:16];
        NSDictionary *e = NSProcessInfo.processInfo.environment;
        note([NSString stringWithFormat:@"start %@ %@ CODEX_HOME=%@ DATA=%@ NODE=%@", who, [[args subarrayWithRange:NSMakeRange(1, args.count - 1)] componentsJoinedByString:@" "], e[@"CODEX_HOME"], e[@"CODEX_ELECTRON_USER_DATA_PATH"], e[@"ELECTRON_RUN_AS_NODE"]]);
        signal(SIGTERM, SIG_IGN);
        dispatch_source_t s = dispatch_source_create(DISPATCH_SOURCE_TYPE_SIGNAL, SIGTERM, 0, dispatch_get_main_queue());
        dispatch_source_set_event_handler(s, ^{ note([NSString stringWithFormat:@"term %@ %@", who, dir]); exit(0); });
        dispatch_resume(s);
        NSString *as = [home stringByAppendingString:@"/sign-in-as"];
        NSString *acct = [[NSString stringWithContentsOfFile:as encoding:NSUTF8StringEncoding error:nil] stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
        if (acct.length && [dir hasPrefix:@"/"]) {
            unlink(as.UTF8String);
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), dispatch_get_main_queue(), ^{
                if ([acct isEqual:@"close"]) exit(0);
                [NSFileManager.defaultManager createDirectoryAtPath:[dir stringByAppendingString:@"/Local Storage/leveldb"] withIntermediateDirectories:YES attributes:nil error:nil];
                [[@"cookies-" stringByAppendingString:acct] writeToFile:[dir stringByAppendingString:@"/Cookies"] atomically:YES encoding:NSUTF8StringEncoding error:nil];
                [[@"ls-" stringByAppendingString:acct] writeToFile:[dir stringByAppendingString:@"/Local Storage/leveldb/000001.log"] atomically:YES encoding:NSUTF8StringEncoding error:nil];
                NSString *cfg = [NSString stringWithFormat:@"{\"theme\":\"x\",\"lastKnownAccountUuid\":\"%@\",\"oauth:tokenCacheV2\":\"%@\"}", acct, [@"djEw" stringByPaddingToLength:400 withString:@"x" startingAtIndex:0]];
                [cfg writeToFile:[dir stringByAppendingString:@"/config.json"] atomically:YES encoding:NSUTF8StringEncoding error:nil];
            });
        }
        NSApplication *app = NSApplication.sharedApplication;
        static D *d; d = [D new]; app.delegate = d;
        [app setActivationPolicy:NSApplicationActivationPolicyRegular];
        [app run];
    }
}
