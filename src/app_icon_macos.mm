// Objective-C++，使用 C++14。只读取系统为本地应用提供的图标，绝不向网站请求 favicon。
// NSWorkspace 的返回值可能由系统共享，先复制再设置输出大小，避免影响其他窗口。
#import <AppKit/AppKit.h>
extern "C" bool portshunt_icon(const char *path, unsigned char *rgba) {
    @autoreleasepool {
        NSString *file = [NSString stringWithUTF8String:path];
        NSRange app = [file rangeOfString:@".app/"];
        // C++14。历史榜可能只有已安装的 .app 包路径，实时连接则给出包内可执行文件。
        // 最外层包名能让浏览器的多个 Helper 和主应用共用图标。
        if (app.location == NSNotFound && ![file hasSuffix:@".app"]) return false;
        NSString *bundle = app.location == NSNotFound ? file : [file substringToIndex:NSMaxRange(app)-1];
        if (![[NSFileManager defaultManager] fileExistsAtPath:bundle]) return false;
        NSImage *image = [[[NSWorkspace sharedWorkspace] iconForFile:bundle] copy];
        if (!image) return false;
        // 固定 sRGB 与预乘透明度，后台采样不接触任何窗口或主线程的图形上下文。
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef ctx = CGBitmapContextCreate(rgba, 32, 32, 8, 128, space,
                                                 kCGImageAlphaPremultipliedLast);
        CGColorSpaceRelease(space);
        if (!ctx) return false;
        NSRect rect = NSMakeRect(0, 0, 32, 32);
        CGImageRef icon = [image CGImageForProposedRect:&rect context:nil hints:nil];
        if (icon) CGContextDrawImage(ctx, rect, icon);
        CGContextRelease(ctx);
        return icon != nullptr;
    }
}
