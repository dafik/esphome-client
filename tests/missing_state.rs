#![cfg(feature = "api-1-16")]

use esphome_client::{
    EspHomeClient,
    types::{API_VERSION, EspHomeMessage},
};
use tokio::{net::TcpListener, time::Duration};

mod support;

fn wire_message(message_id: u16, payload: &[u8]) -> Vec<u8> {
    let mut wire = Vec::with_capacity(4 + payload.len());
    wire.extend_from_slice(&message_id.to_be_bytes());
    wire.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    wire.extend_from_slice(payload);
    wire
}

#[test]
fn api_version_remains_1_16() {
    assert_eq!(API_VERSION, (1, 16));
}

#[test]
fn switch_missing_state_survives_wire_roundtrip() {
    // ID 26; key=0x12345678, state=true, missing_state=true.
    let input = wire_message(26, &[0x0d, 0x78, 0x56, 0x34, 0x12, 0x10, 0x01, 0x20, 0x01]);
    let decoded = EspHomeMessage::decode_wire(&input).expect("valid switch state frame");
    match &decoded {
        EspHomeMessage::SwitchStateResponse(state) => {
            assert!(state.state);
            assert!(state.missing_state);
        }
        other => panic!("expected switch state response, got {other:?}"),
    }
    let output = decoded.encode_wire().expect("switch state re-encodes");

    assert_eq!(output, input, "unknown missing_state flag was dropped");

    let default_input = wire_message(26, &[0x20, 0x01]);
    let default_decoded =
        EspHomeMessage::decode_wire(&default_input).expect("valid default switch state frame");
    match default_decoded {
        EspHomeMessage::SwitchStateResponse(state) => {
            assert!(!state.state);
            assert!(state.missing_state);
        }
        other => panic!("expected switch state response, got {other:?}"),
    }
}

#[test]
fn climate_missing_state_survives_default_and_nondefault_wire_roundtrips() {
    // ID 47; a default state with only missing_state=true.
    let default_input = wire_message(47, &[0x88, 0x01, 0x01]);
    let default_decoded =
        EspHomeMessage::decode_wire(&default_input).expect("valid default climate state frame");
    match &default_decoded {
        EspHomeMessage::ClimateStateResponse(state) => {
            assert!(state.missing_state);
            assert_eq!(state.current_temperature, 0.0);
        }
        other => panic!("expected climate state response, got {other:?}"),
    }
    let default_output = default_decoded
        .encode_wire()
        .expect("default climate state re-encodes");
    assert_eq!(
        default_output, default_input,
        "unknown missing_state flag was dropped from default state"
    );

    // ID 47; key=0x12345678 and missing_state=true.
    let nondefault_input = wire_message(47, &[0x0d, 0x78, 0x56, 0x34, 0x12, 0x88, 0x01, 0x01]);
    let nondefault_decoded = EspHomeMessage::decode_wire(&nondefault_input)
        .expect("valid nondefault climate state frame");
    match &nondefault_decoded {
        EspHomeMessage::ClimateStateResponse(state) => {
            assert!(state.missing_state);
            assert_eq!(state.key, 0x1234_5678);
            assert_eq!(state.current_temperature, 0.0);
        }
        other => panic!("expected climate state response, got {other:?}"),
    }
    let nondefault_output = nondefault_decoded
        .encode_wire()
        .expect("nondefault climate state re-encodes");
    assert_eq!(
        nondefault_output, nondefault_input,
        "unknown missing_state flag was dropped from nondefault state"
    );
}

#[test]
fn omitted_and_explicit_false_flags_keep_legacy_defaults() {
    // For both state responses, absent and explicitly false bools represent the same defaults.
    for (message_id, missing_false) in [(26, &[0x20, 0x00][..]), (47, &[0x88, 0x01, 0x00][..])] {
        let omitted = wire_message(message_id, &[]);
        let explicit_false = wire_message(message_id, missing_false);
        let omitted_decoded = EspHomeMessage::decode_wire(&omitted).expect("empty state frame");
        let false_decoded =
            EspHomeMessage::decode_wire(&explicit_false).expect("false missing_state frame");

        match (&omitted_decoded, &false_decoded) {
            (
                EspHomeMessage::SwitchStateResponse(absent),
                EspHomeMessage::SwitchStateResponse(explicit),
            ) => {
                assert!(!absent.missing_state);
                assert!(!explicit.missing_state);
            }
            (
                EspHomeMessage::ClimateStateResponse(absent),
                EspHomeMessage::ClimateStateResponse(explicit),
            ) => {
                assert!(!absent.missing_state);
                assert!(!explicit.missing_state);
            }
            (left, right) => panic!("unexpected response pair: {left:?}, {right:?}"),
        }

        assert_eq!(omitted_decoded.encode_wire().unwrap(), omitted);
        assert_eq!(false_decoded.encode_wire().unwrap(), omitted);
    }
}

#[tokio::test]
async fn noise_try_read_preserves_switch_and_climate_missing_state() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().expect("test listener address");

    let peer = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.expect("accept client");
        let mut peer = support::NoisePeer::accept(socket).await;
        peer.write(&wire_message(26, &[0x20, 0x01])).await;
        peer.write(&wire_message(47, &[0x88, 0x01, 0x01])).await;
    });

    let mut client = EspHomeClient::builder()
        .address(&address.to_string())
        .timeout(Duration::from_secs(2))
        .key(support::KEY)
        .without_connection_setup()
        .connect()
        .await
        .expect("connect Noise client");

    match client.try_read().await.expect("read switch state") {
        EspHomeMessage::SwitchStateResponse(state) => assert!(state.missing_state),
        other => panic!("expected switch state response, got {other:?}"),
    }
    match client.try_read().await.expect("read climate state") {
        EspHomeMessage::ClimateStateResponse(state) => assert!(state.missing_state),
        other => panic!("expected climate state response, got {other:?}"),
    }

    peer.await
        .expect("Noise peer finishes after sending frames");
}
