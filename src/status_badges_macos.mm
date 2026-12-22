// Objective-C++，C++14。状态图标的交汇线始终交给 AppKit 的模板着色。
// 单独绘制彩色标记，避免把整幅图改为非模板后在浅色菜单栏上看不清。
#import <AppKit/AppKit.h>

@interface PSStatusBadges : NSView
@property(nonatomic) unsigned char mask;
@end

@implementation PSStatusBadges
// Tauri 在按钮上另有一个接收鼠标事件的视图。标记只负责显示，
// 不参与命中测试或读屏导航，菜单点击和包含服务名称、速率的提示仍由原按钮处理。
- (NSView *)hitTest:(NSPoint)point { return nil; }
- (BOOL)isAccessibilityElement { return NO; }
- (BOOL)isFlipped { return YES; }

- (void)drawRect:(NSRect)dirtyRect {
    const NSRect bounds = self.bounds;
    // 22 pt 模板底部留出 4 pt。同一个服务的形状固定，色觉差异不会丢掉全部状态信息。
    const NSInteger count = !!(_mask & 1) + !!(_mask & 2) + !!(_mask & 4);
    CGFloat x = NSMidX(bounds) - (count - 1) * 2.75;
    const CGFloat y = NSMidY(bounds) + 8.75;
    auto draw = [&](NSBezierPath *path, NSColor *color) {
        [color setFill];
        [path fill];
        // 极细的透明描边在亮色背景上隔开色点，暗色菜单栏仍保持轻盈。
        [[NSColor colorWithWhite:0 alpha:0.30] setStroke];
        path.lineWidth = 0.5;
        [path stroke];
        x += 5.5;
    };
    if (_mask & 1) { // 系统代理
        draw([NSBezierPath bezierPathWithOvalInRect:NSMakeRect(x-1.75, y-1.75, 3.5, 3.5)],
             NSColor.systemGreenColor);
    }
    if (_mask & 2) { // TUN
        NSBezierPath *diamond = [NSBezierPath bezierPath];
        [diamond moveToPoint:NSMakePoint(x, y-1.9)];
        [diamond lineToPoint:NSMakePoint(x+1.9, y)];
        [diamond lineToPoint:NSMakePoint(x, y+1.9)];
        [diamond lineToPoint:NSMakePoint(x-1.9, y)];
        [diamond closePath];
        diamond.lineJoinStyle = NSLineJoinStyleRound;
        draw(diamond, NSColor.systemPurpleColor);
    }
    if (_mask & 4) { // 多端口代理
        draw([NSBezierPath bezierPathWithRoundedRect:NSMakeRect(x-2.2, y-1.2, 4.4, 2.4)
                                             xRadius:1.2 yRadius:1.2], NSColor.systemOrangeColor);
    }
}
@end

extern "C" void portshunt_status_badges(const void *item, unsigned char mask) {
    NSStatusBarButton *button = ((__bridge NSStatusItem *)item).button;
    if (!button) return;
    PSStatusBadges *badges = nil;
    for (NSView *child in button.subviews) {
        if ([child isKindOfClass:PSStatusBadges.class]) {
            badges = (PSStatusBadges *)child;
            break;
        }
    }
    if (!mask) {
        [badges removeFromSuperview];
        return;
    }
    if (!badges) {
        // 只在首次启动服务时添加一次。屏幕、缩放比例和菜单栏高度变化时跟随按钮居中。
        badges = [[PSStatusBadges alloc] initWithFrame:button.bounds];
        badges.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
        [button addSubview:badges];
    }
    badges.mask = mask;
    badges.needsDisplay = YES;
}
