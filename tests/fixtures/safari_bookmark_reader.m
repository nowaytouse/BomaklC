// macOS-only acceptance probe. The reader calls our in-memory delegate, not Safari's library.
#import <Foundation/Foundation.h>

@protocol FileReader
+ (BOOL)looksLikeBookmarkFile:(NSURL *)url;
- (void)setDelegate:(id)delegate;
- (BOOL)readFromURL:(NSURL *)url error:(NSError **)error;
@end

@interface Receipt : NSObject
@property NSMutableArray *events;
@end
@implementation Receipt
- (void)beginAddingFolder:(NSString *)name identifier:(NSString *)identifier {
    [_events addObject:@[@"folder", name ?: @""]];
}
- (void)endAddingFolder { [_events addObject:@[@"end"]]; }
- (void)appendBookmarkWithTitle:(NSString *)title urlString:(NSString *)url dateOfLastVisitIfReadingListItem:(NSDate *)date {
    [_events addObject:@[@"bookmark", title ?: @"", url ?: @""]];
}
@end

int main(int argc, const char **argv) {
    @autoreleasepool {
        if (argc != 2) return 2;
        NSBundle *bundle = [NSBundle bundleWithPath:@"/System/Library/PrivateFrameworks/SafariShared.framework"];
        if (![bundle load]) return 77;
        Class cls = NSClassFromString(@"WBSNetscapeBookmarkFileReader");
        id<FileReader> reader = [cls new];
        if (![(id)reader respondsToSelector:@selector(readFromURL:error:)] ||
            ![(id)reader respondsToSelector:@selector(setDelegate:)]) return 77;
        Receipt *receipt = [Receipt new];
        receipt.events = [NSMutableArray array];
        [reader setDelegate:receipt];
        NSURL *url = [NSURL fileURLWithPath:@(argv[1])];
        if (![cls respondsToSelector:@selector(looksLikeBookmarkFile:)]) return 77;
        if (![(Class<FileReader>)cls looksLikeBookmarkFile:url]) {
            fprintf(stderr, "Safari did not recognize a bookmark file.\n");
            return 1;
        }
        NSError *error = nil;
        if (![reader readFromURL:url error:&error]) {
            fprintf(stderr, "%s\n", [[error description] UTF8String]);
            return 1;
        }
        NSData *json = [NSJSONSerialization dataWithJSONObject:receipt.events options:0 error:&error];
        if (!json) return 1;
        fwrite(json.bytes, 1, json.length, stdout);
        return 0;
    }
}
