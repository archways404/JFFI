#import <Foundation/NSFileManager.h>
#import <Foundation/NSURL.h>
#include <stdbool.h>

// Finder can uniquify a name. Only the URL returned by the system identifies
// this operation. Never guess a path or fall back to permanent deletion.
bool jffi_trash_macos(const char *path, bool is_directory, char *result, size_t capacity) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path
                                                     isDirectory:is_directory
                                                   relativeToURL:nil];
        NSURL *recycled = nil;
        if (![[NSFileManager defaultManager] trashItemAtURL:url
                                          resultingItemURL:&recycled
                                                      error:NULL]) return false;
        if (result && ![recycled getFileSystemRepresentation:result maxLength:capacity]) {
            result[0] = 0;
        }
        return true;
    }
}
