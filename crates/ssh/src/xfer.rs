//! Bounded, pipelined positional transfers over SFTP. The engines are generic over the
//! request function so their ordering, short-read and EOF rules are testable without a server.

use std::collections::VecDeque;
use std::future::Future;
use std::io;

use futures_util::stream::{FuturesOrdered, StreamExt};
use netdisk::locale::tr;

/// Default payload per request: OpenSSH's server caps one read at 64 KiB.
pub(crate) const CHUNK: u32 = 64 * 1024;
/// Requests in flight per call, which bounds memory to `CHUNK * WINDOW`.
pub(crate) const WINDOW: usize = 32;

/// Payload size honoring the server's `limits@openssh.com` values.
pub(crate) fn chunk_size(read: Option<u64>, write: Option<u64>, packet: Option<u64>) -> u32 {
    let mut size = u64::from(CHUNK);
    for limit in [read, write] {
        size = size.min(limit.unwrap_or(size));
    }
    if let Some(packet) = packet {
        size = size.min(packet.saturating_sub(1024));
    }
    size.max(1) as u32
}

/// Servers use signed 64-bit offsets: the whole range must fit.
pub(crate) fn check_range(offset: u64, len: usize) -> io::Result<()> {
    match offset.checked_add(len as u64) {
        Some(end) if end <= i64::MAX as u64 => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            tr(
                "Offset outside the range supported by SFTP.",
                "Desplazamiento fuera del rango admitido por SFTP.",
            ),
        )),
    }
}

fn too_long() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        tr(
            "The server returned more data than requested.",
            "El servidor devolvió más datos de los pedidos.",
        ),
    )
}

/// Fills `buf` from `offset` with up to `window` requests in flight. `fetch` returns the
/// bytes of one request, empty at end of file. Returns the length of the contiguous prefix
/// read; fewer than `buf.len()` only at end of file.
pub(crate) async fn read_pipelined<F, Fut>(
    offset: u64,
    buf: &mut [u8],
    chunk: u32,
    window: usize,
    fetch: F,
) -> io::Result<usize>
where
    F: Fn(u64, u32) -> Fut,
    Fut: Future<Output = io::Result<Vec<u8>>>,
{
    let (chunk, window) = (chunk.max(1) as usize, window.max(1));
    let mut pending = FuturesOrdered::new();
    let mut scheduled = 0;
    loop {
        while pending.len() < window && scheduled < buf.len() {
            let (start, len) = (scheduled, chunk.min(buf.len() - scheduled));
            let at = offset.checked_add(start as u64).ok_or_else(too_long)?;
            let request = fetch(at, len as u32);
            pending.push_back(async move { (start, len, request.await) });
            scheduled += len;
        }
        let Some((start, len, reply)) = pending.next().await else {
            return Ok(scheduled);
        };
        let mut data = reply?;
        let mut got = 0;
        loop {
            if data.len() > len - got {
                return Err(too_long());
            }
            buf[start + got..start + got + data.len()].copy_from_slice(&data);
            got += data.len();
            // An empty reply is end of file; later chunks would leave a hole, so drop them.
            if data.is_empty() {
                return Ok(start + got);
            }
            if got == len {
                break;
            }
            let at = offset + (start + got) as u64;
            data = fetch(at, (len - got) as u32).await?;
        }
    }
}

/// Sends `data` at `offset`; succeeds only when every chunk was acknowledged.
pub(crate) async fn write_pipelined<F, Fut>(
    offset: u64,
    data: &[u8],
    chunk: u32,
    window: usize,
    mut send: F,
) -> io::Result<()>
where
    F: FnMut(u64, &[u8]) -> io::Result<Fut>,
    Fut: Future<Output = io::Result<()>>,
{
    let window = window.max(1);
    let mut pending = VecDeque::new();
    let mut at = offset;
    for piece in data.chunks(chunk.max(1) as usize) {
        while pending.len() >= window {
            pending.pop_front().unwrap().await?;
        }
        pending.push_back(send(at, piece)?);
        at = at.checked_add(piece.len() as u64).ok_or_else(too_long)?;
    }
    while let Some(ack) = pending.pop_front() {
        ack.await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    fn block<F: Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 % 251) as u8).collect()
    }

    /// Synthetic file; `max` caps each reply to simulate short reads.
    struct Fake {
        data: Vec<u8>,
        max: usize,
        offsets: Mutex<Vec<u64>>,
        live: AtomicUsize,
        peak: AtomicUsize,
    }

    impl Fake {
        fn new(len: usize, max: usize) -> Self {
            Fake {
                data: pattern(len),
                max,
                offsets: Mutex::default(),
                live: AtomicUsize::new(0),
                peak: AtomicUsize::new(0),
            }
        }

        async fn fetch(&self, offset: u64, len: u32) -> io::Result<Vec<u8>> {
            self.offsets.lock().unwrap().push(offset);
            let now = self.live.fetch_add(1, SeqCst) + 1;
            self.peak.fetch_max(now, SeqCst);
            tokio::task::yield_now().await;
            self.live.fetch_sub(1, SeqCst);
            let start = usize::try_from(offset).unwrap().min(self.data.len());
            let end = (start + len as usize)
                .min(start + self.max)
                .min(self.data.len());
            Ok(self.data[start..end].to_vec())
        }
    }

    #[test]
    fn reads_across_many_chunks_within_window() {
        let fake = Fake::new(100, 4);
        let mut buf = vec![0; 100];
        let n = block(read_pipelined(0, &mut buf, 4, 3, |o, l| fake.fetch(o, l))).unwrap();
        assert_eq!((n, &buf[..]), (100, &fake.data[..]));
        assert!(fake.peak.load(SeqCst) <= 3);
        assert!(fake.peak.load(SeqCst) > 1, "requests must be pipelined");
    }

    #[test]
    fn short_replies_are_refetched_until_the_chunk_is_full() {
        let fake = Fake::new(40, 3);
        let mut buf = vec![0; 40];
        let n = block(read_pipelined(0, &mut buf, 10, 4, |o, l| fake.fetch(o, l))).unwrap();
        assert_eq!((n, &buf[..]), (40, &fake.data[..]));
    }

    #[test]
    fn end_of_file_returns_the_prefix_and_zero_only_at_eof() {
        let fake = Fake::new(25, 100);
        let mut buf = vec![0xAA; 64];
        let n = block(read_pipelined(10, &mut buf, 8, 4, |o, l| fake.fetch(o, l))).unwrap();
        assert_eq!(n, 15);
        assert_eq!(&buf[..15], &fake.data[10..]);
        assert!(buf[15..].iter().all(|b| *b == 0xAA));
        let n = block(read_pipelined(25, &mut buf, 8, 4, |o, l| fake.fetch(o, l))).unwrap();
        assert_eq!(n, 0);
        assert_eq!(
            block(read_pipelined(0, &mut [], 8, 4, |o, l| fake.fetch(o, l))).unwrap(),
            0
        );
    }

    #[test]
    fn data_after_a_hole_is_never_reported() {
        // The first chunk hits end of file while a later one (file grew) has data.
        let mut buf = vec![0; 30];
        let fetch = |o: u64, _l: u32| async move {
            Ok(match o {
                0 => vec![1; 10],
                10 => vec![],
                _ => vec![9; 10],
            })
        };
        assert_eq!(
            block(read_pipelined(0, &mut buf, 10, 3, fetch)).unwrap(),
            10
        );
    }

    #[test]
    fn offsets_beyond_32_bits_are_preserved_and_errors_propagate() {
        let base = 5 * (1u64 << 32) + 7;
        let seen = Mutex::new(Vec::new());
        let mut buf = vec![0; 8];
        let fetch = |o: u64, l: u32| {
            seen.lock().unwrap().push(o);
            async move { Ok(vec![1; l as usize]) }
        };
        assert_eq!(
            block(read_pipelined(base, &mut buf, 4, 2, fetch)).unwrap(),
            8
        );
        assert_eq!(*seen.lock().unwrap(), [base, base + 4]);

        let fail = |_: u64, _: u32| async { Err(io::Error::other("boom")) };
        let e = block(read_pipelined(0, &mut buf, 4, 2, fail)).unwrap_err();
        assert_eq!(e.to_string(), "boom");
    }

    #[test]
    fn reply_longer_than_requested_is_rejected() {
        let mut buf = vec![0; 4];
        let fetch = |_: u64, _: u32| async { Ok(vec![1; 9]) };
        let e = block(read_pipelined(0, &mut buf, 4, 2, fetch)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn writes_every_chunk_once_in_order_within_window() {
        let data = pattern(103);
        let sent = Mutex::new(Vec::<(u64, Vec<u8>)>::new());
        let live = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let send = |o: u64, s: &[u8]| {
            sent.lock().unwrap().push((o, s.to_vec()));
            let now = live.fetch_add(1, SeqCst) + 1;
            peak.fetch_max(now, SeqCst);
            let live = &live;
            Ok(Box::pin(async move {
                tokio::task::yield_now().await;
                live.fetch_sub(1, SeqCst);
                Ok(())
            }))
        };
        let base = (1u64 << 32) + 1;
        block(write_pipelined(base, &data, 10, 3, send)).unwrap();
        let sent = sent.into_inner().unwrap();
        assert_eq!(sent.len(), 11);
        assert!(
            sent.iter()
                .enumerate()
                .all(|(i, (o, _))| *o == base + 10 * i as u64)
        );
        assert_eq!(sent.concat_data(), data);
        assert!(peak.load(SeqCst) <= 3);
    }

    trait ConcatData {
        fn concat_data(&self) -> Vec<u8>;
    }
    impl ConcatData for Vec<(u64, Vec<u8>)> {
        fn concat_data(&self) -> Vec<u8> {
            self.iter().flat_map(|(_, d)| d.clone()).collect()
        }
    }

    #[test]
    fn a_rejected_chunk_fails_the_whole_write() {
        let calls = AtomicUsize::new(0);
        let send = |_: u64, _: &[u8]| {
            let n = calls.fetch_add(1, SeqCst);
            Ok(Box::pin(std::future::ready(if n == 2 {
                Err(io::Error::new(io::ErrorKind::StorageFull, "lleno"))
            } else {
                Ok(())
            })))
        };
        let e = block(write_pipelined(0, &pattern(100), 10, 4, send)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::StorageFull);
    }

    #[test]
    fn empty_write_sends_nothing_and_send_errors_propagate() {
        let send = |_: u64, _: &[u8]| -> io::Result<std::future::Ready<io::Result<()>>> {
            panic!("nothing to send")
        };
        block(write_pipelined(0, &[], 10, 3, send)).unwrap();
        let send = |_: u64, _: &[u8]| -> io::Result<std::future::Ready<io::Result<()>>> {
            Err(io::Error::other("cerrado"))
        };
        assert!(block(write_pipelined(0, b"x", 10, 3, send)).is_err());
    }

    #[test]
    fn range_must_fit_signed_offsets() {
        assert!(check_range(0, 0).is_ok());
        assert!(check_range(i64::MAX as u64 - 4, 4).is_ok());
        for (o, l) in [(i64::MAX as u64 - 3, 4), (u64::MAX, 1), (u64::MAX, 0)] {
            assert_eq!(
                check_range(o, l).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn chunk_size_follows_server_limits() {
        assert_eq!(chunk_size(None, None, None), CHUNK);
        assert_eq!(chunk_size(Some(8192), None, None), 8192);
        assert_eq!(chunk_size(Some(1 << 20), Some(4096), None), 4096);
        assert_eq!(chunk_size(None, None, Some(32768)), 32768 - 1024);
        assert_eq!(chunk_size(Some(512), None, None), 512);
    }

    #[test]
    fn advertised_limits_are_never_exceeded() {
        for limit in [1u64, 512, 1023, 1024, 1025] {
            for (read, write) in [
                (Some(limit), None),
                (None, Some(limit)),
                (Some(limit), Some(limit)),
            ] {
                let size = u64::from(chunk_size(read, write, None));
                assert!((1..=limit).contains(&size), "limit {limit}: {size}");
            }
        }
        // A packet limit leaves room for the request header and never yields an empty chunk.
        for packet in [0u64, 1, 1024, 1025, 2048] {
            let size = chunk_size(None, None, Some(packet));
            assert!(
                size >= 1 && u64::from(size) <= packet.saturating_sub(1024).max(1),
                "{packet}: {size}"
            );
        }
    }
}
