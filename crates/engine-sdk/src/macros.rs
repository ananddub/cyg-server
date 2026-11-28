//! Core WASM export macro (`export_game_room!`) with single-thread WASM cell wrapper.

/// Dispatch a `msg_type` + `payload` to typed `postcard`-decoded handlers without boilerplate.
///
/// ```ignore
/// engine_sdk::dispatch_msg!(ctx, msg_type, payload, {
///     "shoot" => |cmd: ShootCmd| self.fire(pid, cmd),
/// });
/// ```
#[macro_export]
macro_rules! dispatch_msg {
    ($ctx:expr, $msg_type:expr, $payload:expr, { $($name:literal => |$arg:ident : $ty:ty| $body:expr),* $(,)? }) => {{
        match $msg_type {
            $(
                $name => {
                    if let Some($arg) = $ctx.net().decode::<$ty>($payload) {
                        $body;
                        true
                    } else {
                        false
                    }
                }
            )*
            _ => false,
        }
    }};
}

/// Export a [`crate::GameRoom`] implementation as Core WASM `on_*` + `alloc` entrypoints.
#[macro_export]
macro_rules! export_game_room {
    ($ty:ty) => {
        struct __CygRoomCell(std::cell::UnsafeCell<Option<$ty>>);
        unsafe impl Sync for __CygRoomCell {}

        static __CYG_ROOM_CELL: __CygRoomCell = __CygRoomCell(std::cell::UnsafeCell::new(None));

        fn __cyg_with_room<R>(f: impl FnOnce(&mut $ty) -> R) -> R {
            // Single-threaded WASM execution guarantees exclusive access per call.
            let slot = unsafe { &mut *__CYG_ROOM_CELL.0.get() };
            f(slot.get_or_insert_with(Default::default))
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn alloc(len: i32) -> i32 {
            let mut buf = Vec::<u8>::with_capacity(len.max(0) as usize);
            let ptr = buf.as_mut_ptr();
            std::mem::forget(buf);
            ptr as i32
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_create() {
            let host_ver = $crate::abi_version();
            assert!(
                host_ver == $crate::WASM_ABI_VERSION,
                "WASM ABI version mismatch: guest expects {}, host provides {host_ver}",
                $crate::WASM_ABI_VERSION
            );
            __cyg_with_room(|r| {
                if let Some(p) = <$ty as $crate::GameRoom>::plugins(r) {
                    p.dispatch_create(&$crate::RoomContext);
                }
                <$ty as $crate::GameRoom>::on_create(r, &$crate::RoomContext);
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_auth(player_id: i32) -> i32 {
            __cyg_with_room(|r| {
                i32::from(<$ty as $crate::GameRoom>::on_auth(
                    r,
                    &$crate::RoomContext,
                    player_id,
                ))
            })
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_webhook(request_id: i32, status: i32, ptr: i32, len: i32) {
            let body = if ptr != 0 && len > 0 {
                unsafe { Vec::from_raw_parts(ptr as *mut u8, len as usize, len as usize) }
            } else {
                Vec::new()
            };
            __cyg_with_room(|r| {
                <$ty as $crate::GameRoom>::on_webhook(
                    r,
                    &$crate::RoomContext,
                    request_id,
                    status,
                    &body,
                );
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_join(player_id: i32) {
            __cyg_with_room(|r| {
                if let Some(p) = <$ty as $crate::GameRoom>::plugins(r) {
                    p.dispatch_join(&$crate::RoomContext, player_id);
                }
                <$ty as $crate::GameRoom>::on_join(r, &$crate::RoomContext, player_id);
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_tick(tick: i32, dt: f32) {
            __cyg_with_room(|r| {
                if let Some(p) = <$ty as $crate::GameRoom>::plugins(r) {
                    p.dispatch_tick(&$crate::RoomContext, tick, dt);
                }
                <$ty as $crate::GameRoom>::on_tick(r, &$crate::RoomContext, tick, dt);
                <$ty as $crate::GameRoom>::auto_sync(r, &$crate::RoomContext);
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_command(player_id: i32, number: i32, ptr: i32, len: i32) {
            let payload = if ptr != 0 && len > 0 {
                unsafe { Vec::from_raw_parts(ptr as *mut u8, len as usize, len as usize) }
            } else {
                Vec::new()
            };
            __cyg_with_room(|r| {
                <$ty as $crate::GameRoom>::on_command(
                    r,
                    &$crate::RoomContext,
                    player_id,
                    number as u32,
                    &payload,
                );
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_input(player_id: i32, ptr: i32, len: i32) {
            let payload = if ptr != 0 && len > 0 {
                unsafe { Vec::from_raw_parts(ptr as *mut u8, len as usize, len as usize) }
            } else {
                Vec::new()
            };
            __cyg_with_room(|r| {
                if let Some($crate::Envelope::Message { msg_type, payload: body }) =
                    $crate::decode_envelope(&payload)
                {
                    let consumed = <$ty as $crate::GameRoom>::plugins(r).is_some_and(|p| {
                        p.dispatch_message(&$crate::RoomContext, player_id, msg_type, body)
                    });
                    if !consumed {
                        <$ty as $crate::GameRoom>::on_message(
                            r,
                            &$crate::RoomContext,
                            player_id,
                            msg_type,
                            body,
                        );
                    }
                } else {
                    <$ty as $crate::GameRoom>::on_input(
                        r,
                        &$crate::RoomContext,
                        player_id,
                        &payload,
                    );
                }
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_drop(player_id: i32) {
            __cyg_with_room(|r| {
                <$ty as $crate::GameRoom>::on_drop(r, &$crate::RoomContext, player_id);
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_reconnect(player_id: i32) {
            __cyg_with_room(|r| {
                <$ty as $crate::GameRoom>::on_reconnect(r, &$crate::RoomContext, player_id);
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_leave(player_id: i32) {
            __cyg_with_room(|r| {
                if let Some(p) = <$ty as $crate::GameRoom>::plugins(r) {
                    p.dispatch_leave(&$crate::RoomContext, player_id);
                }
                <$ty as $crate::GameRoom>::on_leave(r, &$crate::RoomContext, player_id);
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_dispose() {
            __cyg_with_room(|r| {
                if let Some(p) = <$ty as $crate::GameRoom>::plugins(r) {
                    p.dispatch_dispose(&$crate::RoomContext);
                }
                <$ty as $crate::GameRoom>::on_dispose(r, &$crate::RoomContext);
            });
        }
    };
}
