// C interface of oxide-bench-runtime (runtime/src/lib.rs).
#include <stddef.h>
#include <stdint.h>

size_t oxb_item_size(void);
int32_t oxb_prewarm(void);
int32_t oxb_init(float width, float height, float scale, const char *font_path);
int32_t oxb_begin(uint32_t kind, const void *items, size_t count, uint32_t columns, float column_width, float row_height);
int32_t oxb_set_text(size_t index, const uint8_t *utf8, size_t length);
int32_t oxb_update(const void *items, size_t count, const uint32_t *dirty, size_t dirty_count);
void oxb_scroll(float offset);
int32_t oxb_draw(void *drawable, double time);
int32_t oxb_capture(const char *path, double time);
void oxb_end(void);
double oxb_gpu_ms(uint64_t *frame);
