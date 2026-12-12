// Engine version accessor pins.

use super::SeedTestLayers;
use super::*;

#[test]
fn version_returns_seeded_engine_version() {
    let mut engine = DocumentCore::new();
    engine.seed_test_layers(vec![base_layer()], 42);
    assert_eq!(engine.version(), 42);
}
