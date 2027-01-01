#import <Foundation/Foundation.h>
#include <errno.h>
#include <fcntl.h>
#include <unistd.h>

// A Save panel grants the destination, not arbitrary siblings. Stage a private
// file on the same volume and leave any prior backup intact until rename.
int cw_save_backup(const char *path, const unsigned char *data, size_t len) {
    @autoreleasepool {
        NSFileManager *fm = NSFileManager.defaultManager;
        NSURL *dest = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
        NSURL *dir = [fm URLForDirectory:NSItemReplacementDirectory inDomain:NSUserDomainMask
            appropriateForURL:dest create:YES error:nil];
        if (!dir) return EACCES;
        NSURL *temp = [dir URLByAppendingPathComponent:@"backup.json"];
        int fd = open(temp.fileSystemRepresentation, O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC, 0600);
        int error = fd < 0 ? errno : 0;
        while (!error && len) {
            ssize_t n = write(fd, data, len);
            if (n < 0 && errno == EINTR) continue;
            if (n <= 0) { error = n < 0 ? errno : EIO; break; }
            data += n;
            len -= n;
        }
        if (!error && fsync(fd) != 0) error = errno;
        if (fd >= 0 && close(fd) != 0 && !error) error = errno;
        if (!error && rename(temp.fileSystemRepresentation, path) != 0) error = errno;
        [fm removeItemAtURL:dir error:nil];
        return error;
    }
}

// Keep one read-only scope open per library for background thumbnails and scans.
// Never hold the registry lock while resolving a bookmark on a network volume.
static NSMutableDictionary<NSString *, NSURL *> *opened;
static NSMutableSet<NSString *> *resolving;
static BOOL exiting;

static NSURL *ticket(NSString *key, BOOL create) {
    NSURL *base = [NSFileManager.defaultManager URLForDirectory:NSApplicationSupportDirectory
        inDomain:NSUserDomainMask appropriateForURL:nil create:create error:nil];
    NSURL *dir = [base URLByAppendingPathComponent:@"Catwalk Library Access" isDirectory:YES];
    if (create && ![NSFileManager.defaultManager createDirectoryAtURL:dir
        withIntermediateDirectories:YES attributes:nil error:nil]) return nil;
    return [dir URLByAppendingPathComponent:key isDirectory:NO];
}

static BOOL save(NSURL *url, NSURL *file) {
    if (!file) return NO;
    NSData *data = [url bookmarkDataWithOptions:NSURLBookmarkCreationWithSecurityScope |
        NSURLBookmarkCreationSecurityScopeAllowOnlyReadAccess includingResourceValuesForKeys:nil
        relativeToURL:nil error:nil];
    return data && [data writeToURL:file options:NSDataWritingAtomic error:nil];
}

int cw_remember(const char *key, const char *path) {
    @autoreleasepool {
        NSURL *root = [NSURL fileURLWithPath:@(path) isDirectory:YES];
        return save(root, ticket(@(key), YES));
    }
}

int cw_resume(const char *rawKey, const char *path) {
    @autoreleasepool {
        NSString *key = @(rawKey);
        NSURL *file = ticket(key, NO);
        NSData *data;
        @synchronized ([NSProcessInfo class]) {
            if (exiting || !file) return 0;
            if (opened[key]) return 1;
            data = [NSData dataWithContentsOfURL:file];
            if (!data || [resolving containsObject:key]) return 0;
            if (!resolving) resolving = [NSMutableSet set];
            [resolving addObject:key];
        }
        BOOL stale = NO;
        NSURL *root = [NSURL URLByResolvingBookmarkData:data options:NSURLBookmarkResolutionWithSecurityScope |
            NSURLBookmarkResolutionWithoutUI | NSURLBookmarkResolutionWithoutMounting relativeToURL:nil
            bookmarkDataIsStale:&stale error:nil];
        // A moved folder must go through the user's normal relocation check.
        BOOL started = [root.path isEqualToString:@(path)] && [root startAccessingSecurityScopedResource];
        @synchronized ([NSProcessInfo class]) {
            [resolving removeObject:key];
            if (!started) return 0;
            if (exiting || ![data isEqual:[NSData dataWithContentsOfURL:file]]) {
                [root stopAccessingSecurityScopedResource];
                return 0;
            }
            if (!opened) opened = [NSMutableDictionary dictionary];
            opened[key] = root;
        }
        if (stale) {
            // Only refresh a bookmark if it hasn't been removed or replaced.
            NSData *next = [root bookmarkDataWithOptions:NSURLBookmarkCreationWithSecurityScope |
                NSURLBookmarkCreationSecurityScopeAllowOnlyReadAccess includingResourceValuesForKeys:nil
                relativeToURL:nil error:nil];
            @synchronized ([NSProcessInfo class]) {
                if (next && opened[key] == root && [data isEqual:[NSData dataWithContentsOfURL:file]])
                    [next writeToURL:file options:NSDataWritingAtomic error:nil];
            }
        }
        return 1;
    }
}

void cw_forget(const char *rawKey) {
    @autoreleasepool {
        NSString *key = @(rawKey);
        @synchronized ([NSProcessInfo class]) {
            NSURL *file = ticket(key, NO);
            if (file) [NSFileManager.defaultManager removeItemAtURL:file error:nil];
            [opened[key] stopAccessingSecurityScopedResource];
            [opened removeObjectForKey:key];
        }
    }
}

void cw_close_all(void) {
    @autoreleasepool {
        @synchronized ([NSProcessInfo class]) {
            exiting = YES;
            for (NSURL *root in opened.allValues) [root stopAccessingSecurityScopedResource];
            [opened removeAllObjects];
        }
    }
}
