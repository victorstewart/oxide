#pragma once

#import <UIKit/UIKit.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct
{
   float x, y, w, h;
} OxideTextRect;

typedef struct
{
   size_t utf16;
   float x;
} OxideTextStop;

typedef struct
{
   OxideTextRect rect;
   size_t start, end;
} OxideTextLine;

// Ranges are half-open UTF-16 offsets except line.start/end, which index stops.
// Rectangles and stop x coordinates are absolute in the host drawing space.
typedef struct
{
   uint32_t id;
   int32_t content_type, keyboard_type;
   bool secure;
   OxideTextRect rect;
   const uint8_t *text;
   size_t text_len;
   size_t selection_start, selection_end;
   size_t marked_start, marked_end;
   const OxideTextLine *lines;
   size_t line_count;
   const OxideTextStop *stops;
   size_t stop_count;
} OxideTextField;

typedef struct
{
   bool (*replace)(uint32_t, size_t, size_t, const uint8_t *, size_t);
   bool (*mark)(uint32_t, size_t, size_t, const uint8_t *, size_t);
   bool (*select)(uint32_t, size_t, size_t);
   bool (*focus)(uint32_t);
} OxideTextCallbacks;

void oxide_text_input_attach(UIView *container, UIView *metal, const OxideTextCallbacks *callbacks);
void oxide_text_input_update(const OxideTextField *fields, size_t count, uint32_t focused, float width, float height);
void oxide_text_input_show(void);
void oxide_text_input_hide(void);
bool oxide_text_input_active(void);
