#[test]
fn dominant_driver_alone_cannot_reverse() {
    let w = [4000, 2500, 2000, 1000, 500];
    assert!(!supported([-4000, 0, 100, 0, 0], w, -1));
    assert!(!supported([4000, 0, -100, 0, 0], w, 1));
    assert!(!supported([-4000, 0, 0, 0, 0], w, -1));
}
#[test]
fn other_weighted_evidence_confirms() {
    let w = [4000, 2500, 2000, 1000, 500];
    assert!(supported([-4000, -100, 100, 0, 0], w, -1));
    assert!(supported([4000, 100, -100, 0, 0], w, 1));
    assert!(!supported([-4000, -80, 100, 0, 0], w, -1));
    assert!(!supported([-4000, -1, 0, 0, 0], w, -1));
}
#[test]
fn omitted_components_and_rounding() {
    assert!(!supported(
        [-4000, -1, 0, 0, 0],
        [5000, 2500, 2500, 0, 0],
        -1
    ));
    assert!(supported([-4000, -1, 0, 0, 0], [5000, 2500, 0, 0, 0], -1));
}
