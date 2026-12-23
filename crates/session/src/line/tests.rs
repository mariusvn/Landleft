//! Toy traffic on bad lines. The time is paused: a cut of a minute takes none.

use super::*;
use crate::bad_line::BadLine;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::duplex;

const SLIDER: u32 = 1;
/// 1 Mbit/s.
const SLOW: f64 = 125_000.0;

fn run(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(test);
}

fn milliseconds(count: u64) -> Duration {
    Duration::from_millis(count)
}

fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}

#[derive(Clone, Copy, Debug)]
struct Heard {
    kind: Kind,
    number: u32,
    /// Since the start of the test.
    at: Duration,
    /// Since it was said.
    late: Duration,
}

struct End {
    start: Instant,
    line: Line<u32>,
    heard: Mutex<Vec<Heard>>,
}

impl End {
    fn two(line: fn() -> Line<u32>) -> [Arc<End>; 2] {
        let start = Instant::now();
        [(); 2].map(|()| Arc::new(End { start, line: line(), heard: Mutex::default() }))
    }

    fn packet(&self, kind: Kind, number: u32, size: usize) -> Packet {
        Packet::new(kind, &((number, self.start.elapsed().as_micros() as u64), vec![0u8; size])).unwrap()
    }

    fn heard(&self, kind: Kind) -> Vec<Heard> {
        lock(&self.heard).iter().filter(|heard| heard.kind == kind).copied().collect()
    }

    fn numbers(&self, kind: Kind) -> Vec<u32> {
        self.heard(kind).iter().map(|heard| heard.number).collect()
    }
}

impl Ears for End {
    fn hear(&self, kind: Kind, content: Vec<u8>) -> Result<(), Rubbish> {
        let ((number, said), _) = decode::<((u32, u64), Vec<u8>)>(&content)?;
        let at = self.start.elapsed();
        lock(&self.heard).push(Heard { kind, number, at, late: at.saturating_sub(Duration::from_micros(said)) });
        Ok(())
    }
}

/// Connects again each time the guest sees the line end, as the real one will. The host only sees that another connection came.
async fn stay_connected(bad: Arc<BadLine>, [host, guest]: [Arc<End>; 2], connections: Arc<AtomicUsize>) {
    loop {
        if let Some((at_host, at_guest)) = bad.connect() {
            let there = host.line.attach(guest.line.received()).expect("the host has all that follows");
            let here = guest.line.attach(there.received).expect("the guest has all that follows");
            connections.fetch_add(1, Ordering::Relaxed);
            let host = host.clone();
            tokio::spawn(async move { host.line.keep(at_host, there.connection, &*host).await });
            guest.line.keep(at_guest, here.connection, &*guest).await;
        }
        sleep(milliseconds(500)).await;
    }
}

fn connect(bad: &Arc<BadLine>, ends: &[Arc<End>; 2]) -> Arc<AtomicUsize> {
    let connections = Arc::new(AtomicUsize::new(0));
    tokio::spawn(stay_connected(bad.clone(), ends.clone(), connections.clone()));
    connections
}

#[test]
fn what_is_kept_arrives_once_and_in_order_whatever_happens() {
    run(async {
        let bad = Arc::new(BadLine::new(milliseconds(300), SLOW));
        let ends = End::two(Line::live);
        let connections = connect(&bad, &ends);
        const COUNT: u32 = 2_000;
        let speaking = async {
            for number in 0..COUNT {
                for end in &ends {
                    end.line.say(end.packet(Kind::News, number, if number % 50 == 0 { 30_000 } else { 40 }), None);
                    end.line.say_latest(SLIDER, end.packet(Kind::Latest, number, 0));
                }
                sleep(milliseconds(100)).await;
            }
        };
        let misfortunes = async {
            sleep(seconds(20)).await;
            bad.silence(seconds(3));
            sleep(seconds(20)).await;
            assert_eq!(connections.load(Ordering::Relaxed), 1, "a short silence passed for a cut");
            bad.cut(seconds(10));
            sleep(seconds(30)).await;
            bad.silence(seconds(12));
            sleep(seconds(30)).await;
            bad.cut(seconds(60));
            // with the last ones still on their way
            sleep(milliseconds(99_950)).await;
            bad.cut(Duration::ZERO);
        };
        tokio::join!(speaking, misfortunes);
        sleep(seconds(30)).await;
        assert!(connections.load(Ordering::Relaxed) >= 5);
        for end in &ends {
            assert_eq!(end.numbers(Kind::News), (0..COUNT).collect::<Vec<_>>());
            assert_eq!(end.numbers(Kind::Latest).last(), Some(&(COUNT - 1)), "the last one was lost in a cut");
            let health = end.line.health();
            assert_eq!(health.waiting_for, Duration::ZERO);
            assert!(health.delay.is_some_and(|delay| delay >= milliseconds(595) && delay < milliseconds(700)), "{health:?}");
        }
    });
}

#[test]
fn what_is_latest_only_is_smooth_and_never_late() {
    run(async {
        let bad = Arc::new(BadLine::new(milliseconds(50), SLOW));
        let ends = End::two(Line::live);
        connect(&bad, &ends);
        let [host, guest] = &ends;
        for step in 0..600 {
            guest.line.say_latest(SLIDER, guest.packet(Kind::Latest, step, 40));
            if step == 180 {
                bad.silence(seconds(3));
            }
            sleep(milliseconds(16)).await;
        }
        guest.line.say_latest(SLIDER, guest.packet(Kind::Latest, 600, 40));
        guest.line.say(guest.packet(Kind::Say, 601, 40), Some(&SLIDER));
        sleep(seconds(5)).await;

        let steps = host.heard(Kind::Latest);
        assert!(steps.is_sorted_by_key(|step| step.number));
        let silence = milliseconds(180 * 16);
        for pair in steps.windows(2).filter(|pair| pair[0].at > seconds(1) && pair[1].at < silence) {
            assert!(pair[1].at - pair[0].at <= milliseconds(50), "{pair:?}");
        }
        let old = steps.iter().filter(|step| step.late > seconds(1)).count();
        assert!(old < 40, "{old} steps of the silence came after it");
        let late = steps.iter().filter(|step| step.at > silence + milliseconds(3_600)).map(|step| step.late).max().unwrap();
        assert!(late < milliseconds(150), "{late:?}");
        // the end is the end
        assert!(steps.last().unwrap().number < 600);
        assert_eq!(host.numbers(Kind::Say), [601]);
        assert_eq!(lock(&host.heard).last().unwrap().number, 601);
    });
}

#[test]
fn pictures_do_not_hold_up_letters() {
    run(async {
        let bad = Arc::new(BadLine::new(milliseconds(50), SLOW));
        let (live, bulk) = (End::two(Line::live), End::two(Line::bulk));
        connect(&bad, &live);
        connect(&bad, &bulk);
        for picture in 0..100 {
            bulk[0].line.say_latest(picture, bulk[0].packet(Kind::Picture, picture, 100_000));
        }
        // a long answer takes turns with them
        for part in 0..5 {
            bulk[0].line.say(bulk[0].packet(Kind::Part, part, 60_000), None);
        }
        for letter in 0..300 {
            live[0].line.say(live[0].packet(Kind::News, letter, 20), None);
            sleep(milliseconds(100)).await;
        }
        let mut late: Vec<Duration> = live[1].heard(Kind::News).iter().filter(|letter| letter.at > seconds(3)).map(|letter| letter.late).collect();
        late.sort();
        let (median, worst) = (late[late.len() / 2], late[late.len() - 1]);
        assert!(median < milliseconds(300) && worst < milliseconds(600), "{median:?}, at worst {worst:?}");
        let (pictures, parts) = (bulk[1].numbers(Kind::Picture).len(), bulk[1].numbers(Kind::Part).len());
        // the line carries 3.75 MB meanwhile
        assert!(parts == 5 && pictures > 20, "{pictures} pictures and {parts} parts");
        // what is no longer looked at is not sent
        bulk[0].line.retain_latest(|&picture| picture >= 90);
        sleep(seconds(30)).await;
        let left = bulk[1].numbers(Kind::Picture)[pictures..].to_vec();
        assert!(left.len() <= 12 && left.ends_with(&(90..100u32).collect::<Vec<u32>>()), "{left:?}");
    });
}

#[test]
fn the_pictures_of_five_guests_do_not_hold_up_letters() {
    run(async {
        let bad = Arc::new(BadLine::new(milliseconds(50), SLOW));
        let (start, crowd) = (Instant::now(), Crowd::default());
        let end = |line: Line<u32>| Arc::new(End { start, line, heard: Mutex::default() });
        let guests: Vec<_> = (0..5).map(|_| (End::two(Line::live), [end(Line::bulk_among(&crowd)), end(Line::bulk())])).collect();
        for (live, bulk) in &guests {
            connect(&bad, live);
            connect(&bad, bulk);
            for picture in 0..100 {
                bulk[0].line.say_latest(picture, bulk[0].packet(Kind::Picture, picture, 100_000));
            }
        }
        for letter in 0..300 {
            for (live, _) in &guests {
                live[0].line.say(live[0].packet(Kind::News, letter, 20), None);
            }
            sleep(milliseconds(100)).await;
        }
        let letters = guests.iter().flat_map(|(live, _)| live[1].heard(Kind::News));
        let mut late: Vec<Duration> = letters.filter(|letter| letter.at > seconds(8)).map(|letter| letter.late).collect();
        late.sort();
        let (median, worst) = (late[late.len() / 2], late[late.len() - 1]);
        assert!(median < milliseconds(450), "{median:?}, at worst {worst:?}");
        // and the line is still used
        let pictures: Vec<usize> = guests.iter().map(|(_, bulk)| bulk[1].numbers(Kind::Picture).len()).collect();
        assert!(pictures.iter().sum::<usize>() > 15 && pictures.iter().all(|&count| count > 0), "{pictures:?}");
        for (_, bulk) in &guests {
            bulk[0].line.retain_latest(|_| false);
        }
        sleep(seconds(10)).await;
        assert_eq!(crowd.load(Ordering::Relaxed), 0);
    });
}

#[test]
fn a_fast_line_is_used() {
    run(async {
        let bad = Arc::new(BadLine::new(milliseconds(10), 10_000_000.0));
        let ends = End::two(Line::bulk);
        connect(&bad, &ends);
        for picture in 0..200 {
            ends[0].line.say_latest(picture, ends[0].packet(Kind::Picture, picture, 100_000));
        }
        sleep(seconds(5)).await;
        assert_eq!(ends[1].numbers(Kind::Picture).len(), 200, "20 MB at 10 MB/s");
    });
}

#[test]
fn a_large_packet_is_a_sign_of_life() {
    run(async {
        let bad = Arc::new(BadLine::new(milliseconds(50), SLOW));
        let ends = End::two(Line::live);
        let connections = connect(&bad, &ends);
        ends[1].line.say(ends[1].packet(Kind::Change, 1, 4_000_000), None);
        sleep(seconds(20)).await;
        assert!(ends[1].line.health().waiting_for > seconds(19));
        sleep(seconds(20)).await;
        assert_eq!((ends[0].numbers(Kind::Change), connections.load(Ordering::Relaxed)), (vec![1], 1));
    });
}

#[test]
fn rubbish_closes_its_connection_and_nothing_else() {
    fn of(number: u8, content: &impl Wire) -> Vec<u8> {
        let mut bytes = Vec::new();
        frame(number, content, &mut bytes);
        bytes
    }
    run(async {
        let news = FIRST_KIND + Kind::News as u8;
        for (rubbish, name) in [
            (vec![255; 64], "too long"),
            (of(200, &()), "an unknown kind"),
            (of(ALIVE, &vec![0u8; 100]), "a sign of life that is too long"),
            (of(ALIVE, &7u8), "a sign of life that is too short"),
            (of(RECEIVED, &(3u64, 0u64)), "what was never said"),
            (of(RECEIVED, &(0u64, 3u64)), "bytes that were never sent"),
            (of(GOODBYE, &77u8), "an unknown reason"),
            (of(news, &"not a number".to_string()), "a content of another kind"),
        ] {
            let [end, _] = End::two(Line::live);
            let (mut mine, theirs) = duplex(1 << 20);
            let attached = end.line.attach(0).unwrap();
            let speaking = async {
                mine.write_all(&rubbish).await.unwrap();
                let mut answer = Vec::new();
                mine.read_to_end(&mut answer).await.unwrap();
                drop(mine);
                answer
            };
            let (ended, answer) = tokio::join!(end.line.keep(theirs, attached.connection, &*end), speaking);
            assert!(matches!(ended, Ended::Closed(Reason::Misunderstood)), "{name}: {ended:?}");
            assert!(answer.ends_with(&of(GOODBYE, &Reason::Misunderstood)), "{name}: {answer:?}");
            assert_eq!(end.line.attach(0), None);
        }
        // anything at all, cut anywhere: it ends, without a panic
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..300 {
            let mut rubbish = Vec::new();
            for _ in 0..40 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                // small lengths and known kinds, often
                rubbish.extend([(state >> 8) as u8 % 24, 0, 0, 0, (state >> 16) as u8 % 14, (state >> 24) as u8]);
            }
            let [end, _] = End::two(Line::live);
            let (mut mine, theirs) = duplex(1 << 20);
            let attached = end.line.attach(0).unwrap();
            mine.write_all(&rubbish).await.unwrap();
            mine.shutdown().await.unwrap();
            timeout(seconds(10), end.line.keep(theirs, attached.connection, &*end)).await.unwrap();
        }
    });
}

#[test]
fn a_goodbye_comes_last_and_nobody_is_waited_for() {
    run(async {
        let bad = BadLine::new(milliseconds(50), SLOW);
        let [host, guest] = End::two(Line::live);
        let (at_host, at_guest) = bad.connect().unwrap();
        let (there, here) = (host.line.attach(0).unwrap(), guest.line.attach(0).unwrap());
        for number in 0..100 {
            host.line.say(host.packet(Kind::News, number, 40), None);
        }
        host.line.close(Reason::Stopping);
        let (told, closed) = tokio::join!(guest.line.keep(at_guest, here.connection, &*guest), host.line.keep(at_host, there.connection, &*host));
        assert!(matches!((&told, &closed), (Ended::Told(Reason::Stopping), Ended::Closed(Reason::Stopping))), "{told:?} {closed:?}");
        assert_eq!(guest.numbers(Kind::News).len(), 100);

        // a guest who reads nothing: the host gives them up by itself, and does not wait to close
        let [host, _] = End::two(Line::live);
        let (at_host, _stuck) = duplex(100);
        let attached = host.line.attach(0).unwrap();
        let start = Instant::now();
        let speaking = async {
            for number in 0..40 {
                host.line.say(host.packet(Kind::News, number, 1_000_000), None);
                sleep(milliseconds(10)).await;
            }
        };
        let (ended, ()) = tokio::join!(host.line.keep(at_host, attached.connection, &*host), speaking);
        assert!(matches!(ended, Ended::Closed(Reason::TooFarBehind)), "{ended:?}");
        assert!(start.elapsed() < seconds(3));
        assert_eq!(host.line.attach(0), None);
    });
}
