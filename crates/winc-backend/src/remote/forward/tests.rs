//! 端口转发的测试：本机端口的选择。

use super::*;

fn free_port(preferred: u16) -> io::Result<u16> {
    bind_listeners(None, preferred).map(|(port, _)| port)
}

/// 端口空闲时取它；被占用时另选一个 IPv4、IPv6 都空闲的端口。
///
/// 同时运行的其他测试会占用临时端口，释放后的端口可能被抢走：换一个端口重试。
#[test]
fn a_busy_port_is_replaced_by_a_free_one() {
    let kept = (0..8).any(|_| {
        let Ok(busy) = free_port(0).and_then(|p| TcpListener::bind((Ipv4Addr::LOCALHOST, p)))
        else {
            return false;
        };
        let taken = busy.local_addr().unwrap().port();
        assert_ne!(free_port(taken).unwrap(), taken);
        drop(busy);
        free_port(taken).unwrap() == taken
    });
    assert!(kept);
}

/// 并发多条长连接复用（模拟浏览器 HTTP/1.1 Keep-Alive 6 连接池）经多路复用隧道往返不挂死。
#[test]
fn concurrent_keep_alive_tunnels_complete_without_hanging() {
    use std::io::{BufRead, BufReader};

    let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let remote_port = backend.local_addr().unwrap().port();
    let server_stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&server_stop);
    let backend_thread = thread::spawn(move || {
        while let Ok((stream, _)) = backend.accept() {
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }
            thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut writer = stream;
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 {
                    if writer.write_all(line.as_bytes()).is_err() {
                        break;
                    }
                    line.clear();
                }
            });
        }
    });

    // 通过内存管道在进程内运行完整的 `winc-server` 协议对端。
    let (client_in, server_out) = io::pipe().unwrap();
    let (server_in, client_out) = io::pipe().unwrap();
    let srv = thread::spawn(move || {
        let _ = super::super::serve(server_in, server_out);
    });
    let conn = Arc::new(Connection::over(client_in, client_out).unwrap());

    let (local_port, listeners) = bind_listeners(None, 0).unwrap();
    let (addrs, stopped, active) = spawn_listeners(listeners, &conn, "127.0.0.1", remote_port);

    // 8 条并发长连接，每条连续复发 5 次请求（超过浏览器默认 6 连接池）。
    let workers: Vec<_> = (0..8)
        .map(|i| {
            thread::spawn(move || {
                let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, local_port)).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                for j in 0..5 {
                    let msg = format!("conn-{i}-req-{j}\n");
                    stream.write_all(msg.as_bytes()).unwrap();
                    let mut reply = String::new();
                    reader.read_line(&mut reply).unwrap();
                    assert_eq!(reply, msg);
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }

    stop_listeners(&stopped, &active, &conn, &addrs);
    server_stop.store(true, Ordering::Relaxed);
    let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, remote_port));
    drop(conn);
    let _ = srv.join();
    let _ = backend_thread.join();
}
