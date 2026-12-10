use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener};
use std::process::Command;

fn failed_call(listener: &TcpListener, timeout_ms: &str) -> Value {
    let home = tempfile::tempdir().unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let output = Command::new(env!("CARGO_BIN_EXE_atmos"))
        .env("HOME", home.path())
        .env("ATMOS_NO_UPDATE_CHECK", "1")
        .env("NO_PROXY", "127.0.0.1")
        .env_remove("no_proxy")
        .args([
            "call",
            "test_mutation",
            "--api-url",
            &url,
            "--api-token",
            "fixture",
            "--no-ensure",
            "--timeout-ms",
            timeout_ms,
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn timed_out_product_invoke_is_not_sent_twice() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let failure = failed_call(&listener, "200");
    assert_eq!(failure["error"]["code"], "CLI_ERROR", "{failure}");

    listener.set_nonblocking(true).unwrap();
    let mut requests = Vec::new();
    while let Ok((mut socket, _)) = listener.accept() {
        socket.set_nonblocking(false).unwrap();
        let mut received = String::new();
        socket.read_to_string(&mut received).unwrap();
        if let Some(request_line) = received.lines().next() {
            requests.push(request_line.to_owned());
        }
    }
    assert_eq!(requests, ["POST /api/cli/invoke HTTP/1.1"]);
}

#[test]
fn redirect_does_not_forward_a_product_mutation() {
    let redirected = TcpListener::bind("127.0.0.1:0").unwrap();
    let location = format!("http://{}/other", redirected.local_addr().unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = listener.try_clone().unwrap();
    let reply = std::thread::spawn(move || {
        for socket in server.incoming() {
            let mut reader = BufReader::new(socket.unwrap());
            let mut method = String::new();
            if reader.read_line(&mut method).unwrap() == 0 {
                continue;
            }
            assert_eq!(method, "POST /api/cli/invoke HTTP/1.1\r\n");
            let socket = reader.get_mut();
            write!(socket, "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            socket.shutdown(Shutdown::Write).unwrap();
            std::io::copy(&mut reader, &mut std::io::sink()).unwrap();
            break;
        }
    });
    let failure = failed_call(&listener, "2000");
    assert_eq!(failure["error"]["code"], "HTTP_ERROR", "{failure}");
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("307"));
    reply.join().unwrap();
    redirected.set_nonblocking(true).unwrap();
    assert_eq!(
        redirected.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
