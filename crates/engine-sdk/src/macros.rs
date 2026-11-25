//! Component export macro (`export_game_room!`) with single-thread WASM cell wrapper.

/// Export a [`crate::GameRoom`] implementation as a `cyg:game/game-world` WIT Component.
#[macro_export]
macro_rules! export_game_room {
    ($ty:ty) => {
        struct __CygRoomCell(std::cell::UnsafeCell<Option<$ty>>);
        unsafe impl Sync for __CygRoomCell {}

        static __CYG_ROOM_CELL: __CygRoomCell = __CygRoomCell(std::cell::UnsafeCell::new(None));

        fn __cyg_with_room<R>(f: impl FnOnce(&mut $ty) -> R) -> R {
            // Single-threaded WASM component execution guarantees exclusive access per call.
            let slot = unsafe { &mut *__CYG_ROOM_CELL.0.get() };
            f(slot.get_or_insert_with(Default::default))
        }

        struct __CygGuestComponent;

        impl $crate::Guest for __CygGuestComponent {
            fn on_create() {
                __cyg_with_room(|r| {
                    if let Some(p) = <$ty as $crate::GameRoom>::plugins(r) {
                        p.dispatch_create(&$crate::RoomContext);
                    }
                    <$ty as $crate::GameRoom>::on_create(r, &$crate::RoomContext);
                });
            }

            fn on_join(player_id: i32) {
                __cyg_with_room(|r| {
                    if let Some(p) = <$ty as $crate::GameRoom>::plugins(r) {
                        p.dispatch_join(&$crate::RoomContext, player_id);
                    }
                    <$ty as $crate::GameRoom>::on_join(r, &$crate::RoomContext, player_id);
                });
            }

            fn on_tick(tick: i32, dt: f32) {
                __cyg_with_room(|r| {
                    if let Some(p) = <$ty as $crate::GameRoom>::plugins(r) {
                        p.dispatch_tick(&$crate::RoomContext, tick, dt);
                    }
                    <$ty as $crate::GameRoom>::on_tick(r, &$crate::RoomContext, tick, dt);
                });
            }

            fn on_input(player_id: i32, payload: Vec<u8>) {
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

            fn on_leave(player_id: i32) {
                __cyg_with_room(|r| {
                    if let Some(p) = <$ty as $crate::GameRoom>::plugins(r) {
                        p.dispatch_leave(&$crate::RoomContext, player_id);
                    }
                    <$ty as $crate::GameRoom>::on_leave(r, &$crate::RoomContext, player_id);
                });
            }

            fn on_dispose() {
                __cyg_with_room(|r| {
                    if let Some(p) = <$ty as $crate::GameRoom>::plugins(r) {
                        p.dispatch_dispose(&$crate::RoomContext);
                    }
                    <$ty as $crate::GameRoom>::on_dispose(r, &$crate::RoomContext);
                });
            }
        }

        $crate::export!(__CygGuestComponent with_types_in $crate::bindings);
    };
}
