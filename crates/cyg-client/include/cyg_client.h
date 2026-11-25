#ifndef CYG_CLIENT_H
#define CYG_CLIENT_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct CygClientState CygClientState;

#define CYG_EVENT_NONE           0
#define CYG_EVENT_SCHEMA_READY   1
#define CYG_EVENT_STATE_UPDATED  2
#define CYG_EVENT_ENTITY_REMOVED 3
#define CYG_EVENT_MESSAGE        4
#define CYG_EVENT_TIMED          5

uint8_t* cyg_client_alloc(int32_t len);
void cyg_client_dealloc(uint8_t* ptr, int32_t len);

CygClientState* cyg_client_new(void);
void cyg_client_free(CygClientState* client);

int32_t cyg_client_encode_input(
    CygClientState* client,
    int32_t reliable,
    uint32_t tick,
    const uint8_t* in_ptr,
    int32_t in_len,
    uint8_t* out_ptr,
    int32_t out_cap
);

int32_t cyg_client_encode_msg(
    CygClientState* client,
    const uint8_t* kind_ptr,
    int32_t kind_len,
    const uint8_t* in_ptr,
    int32_t in_len,
    uint8_t* out_ptr,
    int32_t out_cap
);

void cyg_client_feed_packet(CygClientState* client, const uint8_t* in_ptr, int32_t in_len);
int32_t cyg_client_pending_events(const CygClientState* client);

int32_t cyg_client_pop_event(
    CygClientState* client,
    uint32_t* out_a,
    uint32_t* out_b,
    uint8_t* out_name_ptr,
    int32_t out_name_cap,
    int32_t* out_name_len,
    uint8_t* out_data_ptr,
    int32_t out_data_cap,
    int32_t* out_data_len
);

int32_t cyg_client_get_f32(
    const CygClientState* client,
    int32_t entity_id,
    const uint8_t* name_ptr,
    int32_t name_len,
    float* out_val
);

int32_t cyg_client_get_i32(
    const CygClientState* client,
    int32_t entity_id,
    const uint8_t* name_ptr,
    int32_t name_len,
    int32_t* out_val
);

int32_t cyg_client_get_bool(
    const CygClientState* client,
    int32_t entity_id,
    const uint8_t* name_ptr,
    int32_t name_len,
    int32_t* out_val
);

int32_t cyg_client_get_str(
    const CygClientState* client,
    int32_t entity_id,
    const uint8_t* name_ptr,
    int32_t name_len,
    uint8_t* out_ptr,
    int32_t out_cap
);

int32_t cyg_client_entity_ids(const CygClientState* client, int32_t* out_ptr, int32_t out_cap);
int32_t cyg_client_schema_desc(const CygClientState* client, uint8_t* out_ptr, int32_t out_cap);

void cyg_client_predict_input(
    CygClientState* client,
    uint32_t seq,
    float dx,
    float dy,
    float dz,
    float dt
);

void cyg_client_reconcile(
    CygClientState* client,
    uint32_t ack_seq,
    float server_x,
    float server_y,
    float server_z
);

void cyg_client_step_visual(
    CygClientState* client,
    float dt,
    float decay_rate,
    float* out_xyz
);

void cyg_client_interp_push(
    CygClientState* client,
    int32_t entity_id,
    uint32_t server_ms,
    float x,
    float y,
    float z
);

int32_t cyg_client_interp_sample(
    const CygClientState* client,
    int32_t entity_id,
    float render_ms,
    float* out_xyz
);

/* Native UDP transport (Godot, Unity, Unreal, C/C++) */
int32_t cyg_client_connect_udp(CygClientState* client, const uint8_t* addr_ptr, int32_t addr_len);
void cyg_client_disconnect(CygClientState* client);
int32_t cyg_client_send_input(
    CygClientState* client,
    int32_t reliable,
    uint32_t tick,
    const uint8_t* in_ptr,
    int32_t in_len
);
int32_t cyg_client_send_msg(
    CygClientState* client,
    const uint8_t* kind_ptr,
    int32_t kind_len,
    const uint8_t* in_ptr,
    int32_t in_len
);
int32_t cyg_client_poll(CygClientState* client);

#ifdef __cplusplus
}
#endif

#endif /* CYG_CLIENT_H */
