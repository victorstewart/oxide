#import <XCTest/XCTest.h>
#import "../../src/ios/text_input.h"

static NSString *edited;
static NSRange changed;
static NSUInteger updates;

static bool onChange(uint32_t field, size_t start, size_t end, const uint8_t *bytes, size_t length)
{
   edited = [[NSString alloc] initWithBytes:bytes length:length encoding:NSUTF8StringEncoding];
   changed = NSMakeRange(start, end - start);
   ++updates;
   return true;
}

static bool onSelect(uint32_t field, size_t start, size_t end)
{
   changed = NSMakeRange(start, end - start);
   return true;
}

@interface TextInputTests : XCTestCase
@end

@implementation TextInputTests
- (void)testTextInteraction
{
   XCTAssertTrue(NSThread.isMainThread);
   UIView *container = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 320, 400)];
   UIView *metal = [[UIView alloc] initWithFrame:container.bounds];
   [container addSubview:metal];
   OxideTextCallbacks table = { onChange, onChange, onSelect, NULL };
   oxide_text_input_attach(container, metal, &table);
   OxideTextLine line = { { 36, 58, 50, 32 }, 0, 3 };
   OxideTextStop stops[] = { { 0, 36 }, { 1, 54 }, { 3, 86 } };
   char text[] = "a😀";
   OxideTextField field = {
      .id = 1, .rect = { 16, 48, 88, 60 },
      .text = (const uint8_t *)text, .text_len = sizeof(text) - 1,
      .selection_start = 3, .selection_end = 3, .marked_start = SIZE_MAX,
      .lines = &line, .line_count = 1, .stops = stops, .stop_count = 3,
   };
   oxide_text_input_update(&field, 1, 1, 640, 800);
   text[0] = 'z';
   stops[1].x = 73;
   UIView<UITextInput> *view = (UIView<UITextInput> *)container.subviews.lastObject;
   XCTAssertEqual(view.superview, metal.superview);
   XCTAssertTrue(CGRectEqualToRect(view.frame, CGRectMake(8, 24, 44, 30)));
   XCTAssertEqualObjects([view textInRange:[view textRangeFromPosition:view.beginningOfDocument toPosition:view.endOfDocument]], @"a😀");
   UITextPosition *middle = [view positionFromPosition:view.beginningOfDocument offset:1];
   XCTAssertTrue(CGRectEqualToRect([view caretRectForPosition:middle], CGRectMake(19, 5, 0, 16)));
   UITextRange *emoji = [view textRangeFromPosition:middle toPosition:view.endOfDocument];
   XCTAssertEqual([view selectionRectsForRange:emoji].count, 1u);
   XCTAssertTrue(CGRectEqualToRect([view firstRectForRange:emoji], CGRectMake(19, 5, 16, 16)));
   XCTAssertEqual([view offsetFromPosition:view.beginningOfDocument toPosition:[view closestPositionToPoint:CGPointMake(34, 8)]], 3);
   view.selectedTextRange = emoji;
   XCTAssertTrue(NSEqualRanges(changed, NSMakeRange(1, 2)));
   [view deleteBackward];
   XCTAssertEqualObjects(edited, @"");
   XCTAssertTrue(NSEqualRanges(changed, NSMakeRange(1, 2)));
   [view setMarkedText:@"한가을" selectedRange:NSMakeRange(2, 0)];
   UITextPosition *inside = [view positionFromPosition:view.markedTextRange.start offset:1];
   UITextRange *part = [view textRangeFromPosition:inside toPosition:view.selectedTextRange.start];
   [view replaceRange:part withText:@""];
   XCTAssertNotNil(view.markedTextRange);
   XCTAssertEqualObjects(edited, @"한을");
   XCTAssertTrue(NSEqualRanges(changed, NSMakeRange(1, 0)));
   for (NSString *word in @[@"pinyin", @"あい", @"한글", @"ภาษา"])
   {
      updates = 0;
      [view setMarkedText:word selectedRange:NSMakeRange(1, 0)];
      XCTAssertEqualObjects([view textInRange:view.markedTextRange], word);
      XCTAssertEqualObjects(edited, word);
      XCTAssertTrue(NSEqualRanges(changed, NSMakeRange(1, 0)));
      [view deleteBackward];
      XCTAssertNotNil(view.markedTextRange);
      XCTAssertEqualObjects(edited, [word substringFromIndex:1]);
      [view unmarkText];
      XCTAssertNil(view.markedTextRange);
      XCTAssertEqual(updates, 3u);
   }
   oxide_text_input_update(NULL, 0, 0, 640, 800);
}

- (void)testSecureActionsAndCorrection
{
   UIView *container = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 320, 400)];
   UIView *metal = [[UIView alloc] initWithFrame:container.bounds];
   [container addSubview:metal];
   OxideTextCallbacks table = { onChange, onChange, onSelect, NULL };
   oxide_text_input_attach(container, metal, &table);
   const char text[] = "•••";
   OxideTextField field = {
      .id = 2, .secure = true, .content_type = 1,
      .rect = { 16, 48, 88, 60 }, .text = (const uint8_t *)text, .text_len = sizeof(text) - 1,
      .selection_start = 0, .selection_end = 2, .marked_start = SIZE_MAX,
   };
   oxide_text_input_update(&field, 1, 2, 320, 400);
   UIView<UITextInput> *view = (UIView<UITextInput> *)container.subviews.lastObject;
   XCTAssertTrue(view.isSecureTextEntry);
   XCTAssertEqualObjects(view.textContentType, UITextContentTypePassword);
   XCTAssertFalse([view canPerformAction:@selector(copy:) withSender:nil]);
   XCTAssertFalse([view canPerformAction:@selector(cut:) withSender:nil]);
   XCTAssertFalse([view canPerformAction:@selector(select:) withSender:nil]);
   XCTAssertTrue([view canPerformAction:@selector(selectAll:) withSender:nil]);
   [view selectAll:nil];
   XCTAssertTrue(NSEqualRanges(changed, NSMakeRange(0, 3)));
   [view insertText:@"😀"];
   XCTAssertNil(view.markedTextRange);
   XCTAssertEqualObjects([view textInRange:[view textRangeFromPosition:view.beginningOfDocument toPosition:view.endOfDocument]], @"••");
   oxide_text_input_update(&field, 1, 2, 320, 400);
   XCTAssertEqualObjects([view textInRange:[view textRangeFromPosition:view.beginningOfDocument toPosition:view.endOfDocument]], @"•••");
   oxide_text_input_update(NULL, 0, 0, 320, 400);
}
@end
