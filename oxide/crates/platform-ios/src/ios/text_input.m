#import "text_input.h"

_Static_assert(sizeof(OxideTextRect) == 16 && _Alignof(OxideTextRect) == 4, "rect layout");
_Static_assert(sizeof(OxideTextStop) == 16 && _Alignof(OxideTextStop) == 8, "stop layout");
_Static_assert(sizeof(OxideTextLine) == 32 && _Alignof(OxideTextLine) == 8, "line layout");
_Static_assert(sizeof(OxideTextField) == 112 && _Alignof(OxideTextField) == 8, "field layout");
_Static_assert(sizeof(OxideTextCallbacks) == 32 && _Alignof(OxideTextCallbacks) == 8, "callbacks layout");
_Static_assert(offsetof(OxideTextField, rect) == 16 && offsetof(OxideTextField, text) == 32, "field prefix");
_Static_assert(offsetof(OxideTextField, lines) == 80 && offsetof(OxideTextField, stops) == 96, "field geometry");

@interface OxidePosition : UITextPosition
@property(nonatomic) NSUInteger offset;
@end

@implementation OxidePosition
@end

static OxidePosition *position(NSUInteger offset)
{
   OxidePosition *result = [OxidePosition new];
   result.offset = offset;
   return result;
}

static NSUInteger offsetOf(UITextPosition *point)
{
   return [point isKindOfClass:OxidePosition.class] ? ((OxidePosition *)point).offset : 0;
}

static NSRange between(NSUInteger start, NSUInteger end)
{
   return NSMakeRange(MIN(start, end), MAX(start, end) - MIN(start, end));
}

static NSRange clampRange(NSRange range, NSUInteger length)
{
   NSUInteger start = MIN(range.location, length);
   return NSMakeRange(start, MIN(range.length, length - start));
}

@interface OxideRange : UITextRange <NSCopying>
@property(nonatomic) NSRange span;
@end

@implementation OxideRange
- (UITextPosition *)start { return position(self.span.location); }
- (UITextPosition *)end { return position(NSMaxRange(self.span)); }
- (BOOL)isEmpty { return self.span.length == 0; }
- (id)copyWithZone:(NSZone *)zone { return self; }
@end

static OxideRange *rangeFrom(NSRange span)
{
   OxideRange *result = [OxideRange new];
   result.span = span;
   return result;
}

@interface OxideSelectionRect : UITextSelectionRect
@property(nonatomic) CGRect box;
@property(nonatomic) BOOL first;
@property(nonatomic) BOOL last;
@property(nonatomic) BOOL rtl;
@end

@implementation OxideSelectionRect
- (CGRect)rect { return self.box; }
- (BOOL)containsStart { return self.first; }
- (BOOL)containsEnd { return self.last; }
- (BOOL)isVertical { return NO; }
- (NSWritingDirection)writingDirection { return self.rtl ? NSWritingDirectionRightToLeft : NSWritingDirectionLeftToRight; }
@end

// UIKit still manages the highlight and handles. The host draws the insertion point.
@interface OxideBlankCursor : UIView <UITextCursorView>
@property(nonatomic, getter=isBlinking) BOOL blinking;
@end

@implementation OxideBlankCursor
- (void)resetBlinkAnimation {}
@end

@interface OxideRecord : NSObject
@property(nonatomic) OxideTextField field;
@property(nonatomic, copy) NSString *text;
@property(nonatomic, strong) NSData *lines;
@property(nonatomic, strong) NSData *stops;
@end

@implementation OxideRecord
@end

@class OxideInput;
static __weak UIView *containerView;
static __weak UIView *metalView;
static OxideTextCallbacks callbacks;
static NSDictionary<NSNumber *, OxideInput *> *inputs;
static OxideInput *focusedInput;
static BOOL shown;
static BOOL applying;

static NSRange noMark(void)
{
   return NSMakeRange(NSNotFound, 0);
}

static NSString *bullets(NSUInteger count)
{
   return [@"" stringByPaddingToLength:count withString:@"•" startingAtIndex:0];
}

@interface OxideInput : UIView <UITextInput>
@property(nonatomic) uint32_t fieldID;
@property(nonatomic, strong) OxideRecord *record;
@property(nonatomic, copy) NSString *content;
@property(nonatomic) NSRange selection;
@property(nonatomic) NSRange mark;
@property(nonatomic) CGFloat scaleX;
@property(nonatomic) CGFloat scaleY;
@property(nonatomic, weak) id<UITextInputDelegate> inputDelegate;
@property(nonatomic, strong) UITextInputStringTokenizer *tokenizer;
@property(nonatomic, copy) NSDictionary<NSAttributedStringKey, id> *markedTextStyle;
@property(nonatomic, copy) UITextContentType textContentType;
@property(nonatomic, getter=isSecureTextEntry) BOOL secureTextEntry;
@property(nonatomic) UIKeyboardType keyboardType;
@property(nonatomic) UITextAutocapitalizationType autocapitalizationType;
@property(nonatomic) UITextAutocorrectionType autocorrectionType;
@property(nonatomic) UITextSpellCheckingType spellCheckingType;
@property(nonatomic) UITextSmartQuotesType smartQuotesType;
@property(nonatomic) UITextSmartDashesType smartDashesType;
@property(nonatomic) UITextSmartInsertDeleteType smartInsertDeleteType;
@property(nonatomic) UITextInlinePredictionType inlinePredictionType;
@property UIWritingToolsBehavior writingToolsBehavior;
@property(nonatomic) UIKeyboardAppearance keyboardAppearance;
@property(nonatomic) UIReturnKeyType returnKeyType;
@end

@implementation OxideInput

- (instancetype)initWithFrame:(CGRect)frame
{
   self = [super initWithFrame:frame];
   if (self)
   {
      self.opaque = NO;
      self.backgroundColor = UIColor.clearColor;
      self.record = [OxideRecord new];
      self.content = @"";
      self.mark = noMark();
      self.autocorrectionType = UITextAutocorrectionTypeNo;
      self.autocapitalizationType = UITextAutocapitalizationTypeNone;
      self.spellCheckingType = UITextSpellCheckingTypeNo;
      self.smartQuotesType = UITextSmartQuotesTypeNo;
      self.smartDashesType = UITextSmartDashesTypeNo;
      self.smartInsertDeleteType = UITextSmartInsertDeleteTypeNo;
      self.inlinePredictionType = UITextInlinePredictionTypeNo;
      self.writingToolsBehavior = UIWritingToolsBehaviorNone;
      self.keyboardAppearance = UIKeyboardAppearanceDark;
      self.returnKeyType = UIReturnKeyDefault;
      self.tokenizer = [[UITextInputStringTokenizer alloc] initWithTextInput:self];
      UITextInteraction *interaction = [UITextInteraction textInteractionForMode:UITextInteractionModeEditable];
      interaction.textInput = self;
      [self addInteraction:interaction];
   }
   return self;
}

- (void)refreshSelection
{
   for (id<UIInteraction> interaction in self.interactions)
   {
      if ([interaction isKindOfClass:UITextSelectionDisplayInteraction.class])
      {
         UITextSelectionDisplayInteraction *display = (UITextSelectionDisplayInteraction *)interaction;
         if (display.textInput == self && ![display.cursorView isKindOfClass:OxideBlankCursor.class])
         {
            display.cursorView = [OxideBlankCursor new];
         }
         [display setNeedsSelectionUpdate];
      }
   }
}

- (void)apply:(OxideRecord *)record
{
   OxideTextField field = record.field;
   NSRange selection = clampRange(between(field.selection_start, field.selection_end), record.text.length);
   NSRange mark = field.marked_start == SIZE_MAX || field.secure ? noMark() :
      clampRange(between(field.marked_start, field.marked_end), record.text.length);
   BOOL textChanged = ![self.content isEqualToString:record.text] || !NSEqualRanges(self.mark, mark);
   BOOL selectionChanged = !NSEqualRanges(self.selection, selection);
   id<UITextInputDelegate> delegate = self.inputDelegate;
   if (textChanged) [delegate textWillChange:self];
   if (selectionChanged) [delegate selectionWillChange:self];
   self.record = record;
   self.content = record.text;
   self.selection = selection;
   self.mark = mark;
   if (selectionChanged) [delegate selectionDidChange:self];
   if (textChanged) [delegate textDidChange:self];
   [self refreshSelection];
}

- (BOOL)pointInside:(CGPoint)point withEvent:(UIEvent *)event
{
   if (!self.isFirstResponder || !shown || self != focusedInput) return NO;
   CGFloat margin = self.selection.length ? 30 : 0;
   return CGRectContainsPoint(CGRectInset(self.bounds, -margin, -margin), point);
}

- (BOOL)canBecomeFirstResponder { return YES; }
- (UIView *)inputAccessoryView { return metalView.inputAccessoryView; }

- (BOOL)becomeFirstResponder
{
   BOOL success = [super becomeFirstResponder];
   if (success)
   {
      [self refreshSelection];
      if (self != focusedInput)
      {
         dispatch_async(dispatch_get_main_queue(), ^{
            if (self.isFirstResponder && inputs[@(self.fieldID)] == self && focusedInput != self && callbacks.focus)
            {
               callbacks.focus(self.fieldID);
            }
         });
      }
   }
   return success;
}

- (NSArray<UIKeyCommand *> *)keyCommands
{
   return @[
      [UIKeyCommand keyCommandWithInput:UIKeyInputLeftArrow modifierFlags:0 action:@selector(arrow:)],
      [UIKeyCommand keyCommandWithInput:UIKeyInputRightArrow modifierFlags:0 action:@selector(arrow:)]
   ];
}

- (void)arrow:(UIKeyCommand *)command
{
   if (applying)
   {
      dispatch_async(dispatch_get_main_queue(), ^{
         if (self.isFirstResponder) [self arrow:command];
      });
      return;
   }
   [(id<UIKeyInput>)metalView insertText:[command.input isEqualToString:UIKeyInputLeftArrow] ? @"\x1c" : @"\x1d"];
}

- (BOOL)hasText { return self.content.length > 0; }
- (UITextRange *)selectedTextRange { return rangeFrom(self.selection); }
- (UITextRange *)markedTextRange { return self.mark.location == NSNotFound ? nil : rangeFrom(self.mark); }

- (NSRange)span:(UITextRange *)range
{
   return clampRange(between(offsetOf(range.start), offsetOf(range.end)), self.content.length);
}

- (NSString *)textInRange:(UITextRange *)range
{
   return [self.content substringWithRange:[self span:range]];
}

// Predict only UIKit's immediate expectation. Rust synchronously supplies the
// authoritative snapshot, including filtered, formatted and rejected writes.
- (void)edit:(NSRange)span text:(NSString *)text markedSelection:(NSRange)relative
{
   if (applying)
   {
      NSString *copy = [text copy];
      dispatch_async(dispatch_get_main_queue(), ^{
         [self edit:span text:copy markedSelection:relative];
      });
      return;
   }
   if (inputs[@(self.fieldID)] != self) return;
   span = clampRange(span, self.content.length);
   BOOL marking = relative.location != NSNotFound && !self.isSecureTextEntry;
   relative = clampRange(relative, text.length);
   OxideRecord *previous = self.record;
   NSString *expected = self.isSecureTextEntry ? bullets(text.length) : text;
   self.content = [self.content stringByReplacingCharactersInRange:span withString:expected];
   self.mark = marking && text.length ? NSMakeRange(span.location, text.length) : noMark();
   self.selection = marking ? NSMakeRange(span.location + relative.location, relative.length) :
      NSMakeRange(span.location + text.length, 0);
   NSData *bytes = [text dataUsingEncoding:NSUTF8StringEncoding];
   NSRange target = marking ? relative : span;
   bool (*change)(uint32_t, size_t, size_t, const uint8_t *, size_t) = marking ? callbacks.mark : callbacks.replace;
   BOOL accepted = bytes && change && change(self.fieldID, target.location, NSMaxRange(target),
                                             bytes.length ? bytes.bytes : (const uint8_t *)"", bytes.length);
   if (!accepted && self.record == previous)
   {
      applying = YES;
      [self apply:previous];
      applying = NO;
   }
   [self refreshSelection];
}

- (void)setSelectedTextRange:(UITextRange *)range
{
   if (!range) return;
   NSRange span = [self span:range];
   if (applying)
   {
      dispatch_async(dispatch_get_main_queue(), ^{ self.selectedTextRange = rangeFrom(span); });
      return;
   }
   if (inputs[@(self.fieldID)] != self || NSEqualRanges(span, self.selection)) return;
   OxideRecord *previous = self.record;
   self.selection = span;
   if ((!callbacks.select || !callbacks.select(self.fieldID, span.location, NSMaxRange(span))) && self.record == previous)
   {
      applying = YES;
      [self apply:previous];
      applying = NO;
   }
   [self refreshSelection];
}

- (void)replaceRange:(UITextRange *)range withText:(NSString *)text
{
   NSRange span = [self span:range];
   if (self.mark.location != NSNotFound && !NSEqualRanges(span, self.mark) &&
       span.location >= self.mark.location && NSMaxRange(span) <= NSMaxRange(self.mark))
   {
      // Replacing only part of an unfinished word updates the composition.
      NSRange local = NSMakeRange(span.location - self.mark.location, span.length);
      NSString *word = [[self.content substringWithRange:self.mark] stringByReplacingCharactersInRange:local withString:text];
      [self setMarkedText:word selectedRange:NSMakeRange(local.location + text.length, 0)];
      return;
   }
   [self edit:span text:text markedSelection:noMark()];
}

- (void)insertText:(NSString *)text
{
   [self edit:self.mark.location == NSNotFound ? self.selection : self.mark text:text markedSelection:noMark()];
}

- (void)setMarkedText:(NSString *)text selectedRange:(NSRange)range
{
   if (range.location == NSNotFound) range = NSMakeRange(text.length, 0);
   [self edit:self.mark.location == NSNotFound ? self.selection : self.mark text:text ?: @"" markedSelection:range];
}

- (void)unmarkText
{
   if (self.mark.location != NSNotFound)
   {
      [self edit:self.mark text:[self.content substringWithRange:self.mark] markedSelection:noMark()];
   }
}

- (void)deleteBackward
{
   NSRange span = self.selection;
   if (!span.length)
   {
      if (!span.location) return;
      span = [self.content rangeOfComposedCharacterSequenceAtIndex:span.location - 1];
   }
   [self replaceRange:rangeFrom(span) withText:@""];
}

- (UITextPosition *)beginningOfDocument { return position(0); }
- (UITextPosition *)endOfDocument { return position(self.content.length); }

- (UITextRange *)textRangeFromPosition:(UITextPosition *)from toPosition:(UITextPosition *)to
{
   return rangeFrom(clampRange(between(offsetOf(from), offsetOf(to)), self.content.length));
}

- (NSComparisonResult)comparePosition:(UITextPosition *)a toPosition:(UITextPosition *)b
{
   return offsetOf(a) < offsetOf(b) ? NSOrderedAscending :
      offsetOf(a) > offsetOf(b) ? NSOrderedDescending : NSOrderedSame;
}

- (NSInteger)offsetFromPosition:(UITextPosition *)from toPosition:(UITextPosition *)to
{
   return (NSInteger)offsetOf(to) - (NSInteger)offsetOf(from);
}

- (UITextPosition *)positionFromPosition:(UITextPosition *)from offset:(NSInteger)delta
{
   NSInteger index = (NSInteger)MIN(offsetOf(from), self.content.length);
   if (delta < -index || delta > (NSInteger)self.content.length - index) return nil;
   return position(index + delta);
}

- (NSUInteger)rowAt:(NSUInteger)offset
{
   OxideTextField field = self.record.field;
   // A soft-wrap boundary belongs to the later line.
   for (NSUInteger i = field.line_count; i > 0; --i)
   {
      OxideTextLine line = field.lines[i - 1];
      if (line.start < line.end && field.stops[line.start].utf16 <= offset) return i - 1;
   }
   return 0;
}

- (CGFloat)xAt:(NSUInteger)offset line:(OxideTextLine)line
{
   OxideTextField field = self.record.field;
   float x = line.rect.x;
   for (NSUInteger i = line.start; i < line.end; ++i)
   {
      x = field.stops[i].x;
      if (field.stops[i].utf16 >= offset) break;
   }
   return (x - field.rect.x) * self.scaleX;
}

- (CGRect)caretRectForPosition:(UITextPosition *)point
{
   OxideTextField field = self.record.field;
   if (!field.line_count) return CGRectMake(0, 0, 0, self.bounds.size.height);
   OxideTextLine line = field.lines[[self rowAt:offsetOf(point)]];
   return CGRectMake([self xAt:offsetOf(point) line:line], (line.rect.y - field.rect.y) * self.scaleY,
                     0, line.rect.h * self.scaleY);
}

- (NSArray<UITextSelectionRect *> *)selectionRectsForRange:(UITextRange *)range
{
   NSMutableArray *boxes = [NSMutableArray array];
   NSRange span = [self span:range];
   if (!span.length) return boxes;
   OxideTextField field = self.record.field;
   for (NSUInteger i = 0; i < field.line_count; ++i)
   {
      OxideTextLine line = field.lines[i];
      if (line.start == line.end) continue;
      NSUInteger start = MAX(field.stops[line.start].utf16, span.location);
      NSUInteger end = MIN(field.stops[line.end - 1].utf16, NSMaxRange(span));
      if (start >= end) continue;
      CGFloat x = [self xAt:start line:line];
      CGFloat other = [self xAt:end line:line];
      OxideSelectionRect *box = [OxideSelectionRect new];
      box.box = CGRectMake(MIN(x, other), (line.rect.y - field.rect.y) * self.scaleY,
                           fabs(x - other), line.rect.h * self.scaleY);
      box.rtl = x > other;
      [boxes addObject:box];
   }
   ((OxideSelectionRect *)boxes.firstObject).first = YES;
   ((OxideSelectionRect *)boxes.lastObject).last = YES;
   return boxes;
}

- (CGRect)firstRectForRange:(UITextRange *)range
{
   UITextSelectionRect *first = [self selectionRectsForRange:range].firstObject;
   return first ? first.rect : [self caretRectForPosition:range.start];
}

- (UITextPosition *)closestPositionToPoint:(CGPoint)point withinRange:(UITextRange *)range
{
   OxideTextField field = self.record.field;
   NSRange span = [self span:range];
   CGFloat bestY = CGFLOAT_MAX;
   CGFloat bestX = CGFLOAT_MAX;
   NSUInteger nearest = span.location;
   for (NSUInteger i = 0; i < field.line_count; ++i)
   {
      OxideTextLine line = field.lines[i];
      CGFloat dy = fabs((line.rect.y + line.rect.h * 0.5 - field.rect.y) * self.scaleY - point.y);
      if (dy > bestY) continue;
      for (NSUInteger j = line.start; j < line.end; ++j)
      {
         OxideTextStop stop = field.stops[j];
         if (stop.utf16 < span.location || stop.utf16 > NSMaxRange(span)) continue;
         CGFloat dx = fabs((stop.x - field.rect.x) * self.scaleX - point.x);
         if (dy < bestY || dx < bestX)
         {
            nearest = stop.utf16;
            bestX = dx;
            bestY = dy;
         }
      }
   }
   return position(nearest);
}

- (UITextPosition *)closestPositionToPoint:(CGPoint)point
{
   return [self closestPositionToPoint:point withinRange:rangeFrom(NSMakeRange(0, self.content.length))];
}

- (UITextPosition *)positionFromPosition:(UITextPosition *)from inDirection:(UITextLayoutDirection)direction offset:(NSInteger)delta
{
   if (!delta) return from;
   if (delta == NSIntegerMin) return nil;
   if (direction == UITextLayoutDirectionLeft || direction == UITextLayoutDirectionRight)
   {
      BOOL rtl = [self baseWritingDirectionForPosition:from inDirection:UITextStorageDirectionForward] == NSWritingDirectionRightToLeft;
      return [self positionFromPosition:from offset:((direction == UITextLayoutDirectionLeft) != rtl) ? -delta : delta];
   }
   OxideTextField field = self.record.field;
   NSInteger row = [self rowAt:offsetOf(from)];
   NSInteger step = direction == UITextLayoutDirectionUp ? -delta : delta;
   if (step < -row || step >= (NSInteger)field.line_count - row) return nil;
   OxideTextLine line = field.lines[row + step];
   CGPoint target = CGPointMake(CGRectGetMinX([self caretRectForPosition:from]),
                                (line.rect.y + line.rect.h * 0.5 - field.rect.y) * self.scaleY);
   return [self closestPositionToPoint:target];
}

- (UITextPosition *)positionWithinRange:(UITextRange *)range farthestInDirection:(UITextLayoutDirection)direction
{
   if (direction == UITextLayoutDirectionUp) return range.start;
   if (direction == UITextLayoutDirectionDown) return range.end;
   BOOL rtl = [self baseWritingDirectionForPosition:range.start inDirection:UITextStorageDirectionForward] == NSWritingDirectionRightToLeft;
   return (direction == UITextLayoutDirectionLeft) != rtl ? range.start : range.end;
}

- (UITextRange *)characterRangeByExtendingPosition:(UITextPosition *)point inDirection:(UITextLayoutDirection)direction
{
   if (direction == UITextLayoutDirectionUp || direction == UITextLayoutDirectionDown)
   {
      UITextPosition *next = [self positionFromPosition:point inDirection:direction offset:1];
      return next ? [self textRangeFromPosition:point toPosition:next] : nil;
   }
   NSUInteger index = MIN(offsetOf(point), self.content.length);
   BOOL rtl = [self baseWritingDirectionForPosition:point inDirection:UITextStorageDirectionForward] == NSWritingDirectionRightToLeft;
   if ((direction == UITextLayoutDirectionLeft) != rtl)
   {
      if (!index) return nil;
      --index;
   }
   if (index >= self.content.length) return nil;
   return rangeFrom([self.content rangeOfComposedCharacterSequenceAtIndex:index]);
}

- (UITextRange *)characterRangeAtPoint:(CGPoint)point
{
   UITextPosition *nearest = [self closestPositionToPoint:point];
   CGFloat x = CGRectGetMinX([self caretRectForPosition:nearest]);
   return [self characterRangeByExtendingPosition:nearest inDirection:point.x < x ? UITextLayoutDirectionLeft : UITextLayoutDirectionRight];
}

- (NSWritingDirection)baseWritingDirectionForPosition:(UITextPosition *)point inDirection:(UITextStorageDirection)direction
{
   OxideTextField field = self.record.field;
   if (!field.line_count) return NSWritingDirectionNatural;
   OxideTextLine line = field.lines[[self rowAt:offsetOf(point)]];
   if (line.start == line.end) return NSWritingDirectionNatural;
   return field.stops[line.start].x > field.stops[line.end - 1].x ? NSWritingDirectionRightToLeft : NSWritingDirectionLeftToRight;
}

- (void)setBaseWritingDirection:(NSWritingDirection)direction forRange:(UITextRange *)range
{
   // The host derives writing direction from the shaped text.
}

- (BOOL)canPerformAction:(SEL)action withSender:(id)sender
{
   if (action == @selector(paste:)) return UIPasteboard.generalPasteboard.hasStrings;
   if (action == @selector(selectAll:)) return self.hasText && self.selection.length < self.content.length;
   if (self.isSecureTextEntry) return NO;
   if (action == @selector(copy:) || action == @selector(cut:)) return self.selection.length > 0;
   if (action == @selector(select:)) return self.hasText && !self.selection.length;
   return [super canPerformAction:action withSender:sender];
}

- (void)copy:(id)sender
{
   if (!self.isSecureTextEntry && self.selection.length)
   {
      UIPasteboard.generalPasteboard.string = [self.content substringWithRange:self.selection];
   }
}

- (void)cut:(id)sender
{
   if (self.isSecureTextEntry || !self.selection.length) return;
   [self copy:sender];
   [self replaceRange:self.selectedTextRange withText:@""];
}

- (void)paste:(id)sender
{
   NSString *text = UIPasteboard.generalPasteboard.string;
   if (text.length) [self insertText:text];
}

- (void)selectAll:(id)sender
{
   self.selectedTextRange = rangeFrom(NSMakeRange(0, self.content.length));
}

- (void)select:(id)sender
{
   if (self.isSecureTextEntry) return;
   UITextPosition *point = self.selectedTextRange.start;
   UITextRange *word = [self.tokenizer rangeEnclosingPosition:point withGranularity:UITextGranularityWord inDirection:UITextStorageDirectionForward];
   self.selectedTextRange = word ?: [self.tokenizer rangeEnclosingPosition:point withGranularity:UITextGranularityWord inDirection:UITextStorageDirectionBackward];
}
@end

// First responder transitions can synchronously initiate another host event.
// Never perform one while borrowing a snapshot or inside an edit callback.
static void reconcileResponders(BOOL fallback)
{
   dispatch_async(dispatch_get_main_queue(), ^{
      if (shown && focusedInput && !focusedInput.isFirstResponder)
      {
         [focusedInput becomeFirstResponder];
      }
      else if (shown && !focusedInput && fallback)
      {
         [metalView becomeFirstResponder];
      }
      if (!shown)
      {
         for (OxideInput *view in inputs.allValues)
         {
            if (view.isFirstResponder) [view resignFirstResponder];
         }
      }
   });
}

static void retire(OxideInput *view)
{
   dispatch_async(dispatch_get_main_queue(), ^{
      if (view.isFirstResponder) [view resignFirstResponder];
      [view removeFromSuperview];
   });
}

void oxide_text_input_attach(UIView *container, UIView *metal, const OxideTextCallbacks *table)
{
   for (OxideInput *view in inputs.allValues) retire(view);
   inputs = nil;
   focusedInput = nil;
   containerView = container;
   metalView = metal;
   callbacks = table ? *table : (OxideTextCallbacks){0};
   shown = NO;
}

static void applyRecords(NSArray<OxideRecord *> *records, uint32_t focused, float width, float height)
{
   UIView *container = containerView;
   UIView *metal = metalView;
   if (!container || !metal) return;
   applying = YES;
   OxideInput *previous = focusedInput;
   NSMutableDictionary *current = [NSMutableDictionary dictionaryWithCapacity:records.count];
   [UIView performWithoutAnimation:^{
      for (OxideRecord *record in records)
      {
         OxideTextField field = record.field;
         OxideInput *view = inputs[@(field.id)];
         if (view && (view.isSecureTextEntry != field.secure ||
                      view.record.field.content_type != field.content_type ||
                      view.record.field.keyboard_type != field.keyboard_type))
         {
            view = nil;
         }
         if (!view)
         {
            view = [[OxideInput alloc] initWithFrame:CGRectZero];
            view.fieldID = field.id;
            view.secureTextEntry = field.secure;
            switch (field.content_type)
            {
               case 1: view.textContentType = UITextContentTypePassword; break;
               case 2: view.textContentType = UITextContentTypeOneTimeCode; break;
               case 3: view.textContentType = UITextContentTypeUsername; break;
               default: view.textContentType = nil; break;
            }
            switch (field.keyboard_type)
            {
               case 1: view.keyboardType = UIKeyboardTypeNumberPad; break;
               case 2: view.keyboardType = UIKeyboardTypeASCIICapable; break;
               default: view.keyboardType = UIKeyboardTypeDefault; break;
            }
            [container insertSubview:view aboveSubview:metal];
         }
         current[@(field.id)] = view;
         view.scaleX = metal.bounds.size.width / width;
         view.scaleY = metal.bounds.size.height / height;
         CGRect frame = CGRectMake(field.rect.x * view.scaleX, field.rect.y * view.scaleY,
                                   field.rect.w * view.scaleX, field.rect.h * view.scaleY);
         view.frame = [metal convertRect:frame toView:container];
         [view apply:record];
      }
   }];
   NSDictionary *old = inputs;
   inputs = current;
   focusedInput = current[@(focused)];
   applying = NO;
   if (previous != focusedInput) reconcileResponders(previous != nil);
   for (NSNumber *key in old)
   {
      if (old[key] != inputs[key]) retire(old[key]);
   }
}

void oxide_text_input_update(const OxideTextField *fields, size_t count, uint32_t focused, float width, float height)
{
   if (count && (!fields || !(width > 0) || !(height > 0))) return;
   NSMutableArray *records = [NSMutableArray arrayWithCapacity:count];
   for (size_t i = 0; i < count; ++i)
   {
      OxideTextField field = fields[i];
      if ((field.text_len && !field.text) || (field.line_count && !field.lines) || (field.stop_count && !field.stops)) return;
      if (field.line_count > SIZE_MAX / sizeof(OxideTextLine) || field.stop_count > SIZE_MAX / sizeof(OxideTextStop)) return;
      for (size_t row = 0; row < field.line_count; ++row)
      {
         if (field.lines[row].start > field.lines[row].end || field.lines[row].end > field.stop_count) return;
      }
      OxideRecord *record = [OxideRecord new];
      NSString *text = field.text_len ? [[NSString alloc] initWithBytes:field.text length:field.text_len encoding:NSUTF8StringEncoding] : @"";
      if (!text) return;
      record.text = field.secure ? bullets(text.length) : text;
      record.lines = [NSData dataWithBytes:field.lines length:field.line_count * sizeof(OxideTextLine)];
      record.stops = [NSData dataWithBytes:field.stops length:field.stop_count * sizeof(OxideTextStop)];
      field.text = NULL;
      field.lines = record.lines.bytes;
      field.stops = record.stops.bytes;
      record.field = field;
      [records addObject:record];
   }
   if (NSThread.isMainThread)
   {
      applyRecords(records, focused, width, height);
   }
   else
   {
      dispatch_async(dispatch_get_main_queue(), ^{ applyRecords(records, focused, width, height); });
   }
}

void oxide_text_input_show(void)
{
   shown = YES;
   reconcileResponders(NO);
}

void oxide_text_input_hide(void)
{
   shown = NO;
   reconcileResponders(NO);
}

bool oxide_text_input_active(void)
{
   return shown && focusedInput != nil;
}
