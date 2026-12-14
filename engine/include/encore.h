// Encore's Rust engine (engine/src/lib.rs), imported by the Swift app as its bridging header.
//
// Events arrive through one callback on engine threads. `json` is a NUL-terminated JSON object and `bytes`
// optional raw data (NULL and 0 when there is none). Both belong to the engine and are valid only during the
// call: copy them before returning.
#ifndef ENCORE_H
#define ENCORE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// {"track": {"id","title","artist","album","duration","source"} | null, "playing", "elapsed", "timestamp"}
#define ENCORE_EVENT_SNAPSHOT 1
// {"trackID"}; bytes = encoded cover image, none when there is no artwork
#define ENCORE_EVENT_ARTWORK 2
// {"trackID", "format": "Lossless" | "Hi-Res Lossless" | "Dolby Atmos" | null}
#define ENCORE_EVENT_FORMAT 3
// {"trackID", "result": {"kind": "none" | "loading" | "plain" (+ "text") | "synced" (+ "lines")}}
#define ENCORE_EVENT_LYRICS 4
// {"index": n | null}
#define ENCORE_EVENT_ACTIVE_LINE 5
// {"trackID", "url": HLS master playlist | null}
#define ENCORE_EVENT_MOTION 6
// {}; bytes = 5 little-endian float32 band levels, 0...1
#define ENCORE_EVENT_LEVELS 7
// {"locked": bool}
#define ENCORE_EVENT_LOCK 8

typedef void (*EncoreCallback)(void *context, int32_t kind, const char *json, const uint8_t *bytes, size_t len);

// Starts the engine once (later calls are ignored). config_json keys: adapterScript, adapterFramework,
// cacheDirectory, storefront, appleMusicToken, useAnimatedArtwork. Call from the main thread.
void encore_start(const char *config_json, EncoreCallback callback, void *context);

// Applies changed settings: any of storefront, appleMusicToken, useAnimatedArtwork.
void encore_configure(const char *settings_json);

#define ENCORE_COMMAND_PLAY 0
#define ENCORE_COMMAND_PAUSE 1
#define ENCORE_COMMAND_TOGGLE 2
#define ENCORE_COMMAND_NEXT 3
#define ENCORE_COMMAND_PREVIOUS 4
#define ENCORE_COMMAND_SEEK 5
void encore_send(int32_t command, double seconds);

// Playback position of the shown track right now, in seconds.
double encore_position(void);

// Favourite state of the shown track if it is still track_id, after flipping it when toggle is true.
// 1 favourite, 0 not, -1 unknown. Blocks on AppleScript: call off the main thread.
int32_t encore_favorite(const char *track_id, bool toggle);

// Live level meter; bands arrive as ENCORE_EVENT_LEVELS. Returns false if capture couldn't start.
bool encore_levels_start(void);
void encore_levels_stop(void);

// Ends the engine's child processes and audio capture. Call when the app quits.
void encore_shutdown(void);

// True when ENCORE_DEMO is set (made-up track and lyrics, no real sources).
bool encore_demo_enabled(void);

#endif
