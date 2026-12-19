//! `background` 模块的测试：线程复用与空闲退出、任务互相等待不死锁、`split` 的结果顺序，以及
//! 没有帮手时由调用线程完成。

use std::sync::mpsc;
use std::time::Instant;

use super::*;

fn leaked(max: usize, keep_alive: Duration) -> &'static Pool {
    Box::leak(Box::new(Pool::new(max, keep_alive)))
}

#[test]
fn tasks_that_wait_for_each_other_do_not_deadlock() {
    let pool = leaked(4, Duration::from_secs(1));

    // 第一个任务等待第二个任务发来的消息：线程数未达上限时会新建线程，第二个任务不会
    // 排在第一个之后而造成死锁。
    let (sender, receiver) = mpsc::channel::<()>();
    let (done, finished) = mpsc::channel();
    pool.spawn(Box::new(move || {
        receiver.recv().unwrap();
        done.send(()).unwrap();
    }));
    pool.spawn(Box::new(move || sender.send(()).unwrap()));
    finished.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn split_keeps_the_order_and_finishes_without_helpers() {
    let pool = leaked(4, Duration::from_secs(1));
    let squares = split_in(pool, 100, 4, |i| i * i);
    assert_eq!(squares, (0..100).map(|i| i * i).collect::<Vec<_>>());

    // 线程池中唯一的线程被占用，没有帮手可用：调用线程独立完成全部份，不会死等。
    let busy = leaked(1, Duration::from_secs(1));
    let (release, blocked) = mpsc::channel::<()>();
    busy.spawn(Box::new(move || {
        let _ = blocked.recv();
    }));
    let started = Instant::now();
    let sums = split_in(busy, 10, 4, |i| i + 1);
    assert_eq!(sums, (1..=10).collect::<Vec<_>>());
    assert!(started.elapsed() < Duration::from_secs(1));
    release.send(()).unwrap();
}
