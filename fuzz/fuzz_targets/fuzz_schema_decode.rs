#![no_main]
use libfuzzer_sys::fuzz_target;
use engine_schema::SchemaDescriptor;

fuzz_target!(|data: &[u8]| {
    let _ = SchemaDescriptor::decode(data);
});
