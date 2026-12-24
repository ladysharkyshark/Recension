// live LABEL SECONDS : looks up albums with pauses of 0 to 3 seconds in between, and
// counts what happens. The pauses are the same every time.
use musicbrainz_api::{model::ReleaseGroup, prelude::*};
use std::{collections::BTreeMap, sync::{Arc, Mutex}, time::{Duration, Instant}};
const IDS: [&str; 3] = ["810272e0-aef1-3d85-b2d3-e512e87fc38c", "46482030-ef12-319c-9c5a-5d04c39d574b", "f5093c06-23e3-404f-aeaa-40f72885ee3a"];
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let refused = Arc::new(Mutex::new(BTreeMap::<String, usize>::new()));
    let seen = refused.clone();
    let client = musicbrainz_api_ureq::builder()
        .user_agent(UserAgent::new("Recension", "0.0.0", Contact::url("https://github.com/ladysharkyshark/Recension")).unwrap())
        .throttle(Throttle::shared())
        .on_rate_limited(move |info| *seen.lock().unwrap().entry(format!("{:?} retry after {:?}", info.scope, info.retry_after)).or_default() += 1)
        .build().unwrap();
    let start = Instant::now();
    let length = Duration::from_secs(args[2].parse().unwrap());
    let (mut times, mut errors) = (vec![], vec![]);
    let mut pauses = 0_u64;
    while start.elapsed() < length {
        pauses += 1;
        std::thread::sleep(Duration::from_millis(pauses * 1_234_567 % 3000));
        let id: Mbid<ReleaseGroup> = IDS[times.len() % 3].parse().unwrap();
        let begin = Instant::now();
        match client.lookup::<ReleaseGroup>(id).send() {
            Ok(_) => times.push(begin.elapsed().as_millis()),
            Err(error) => errors.push(error.to_string()),
        }
    }
    println!("{} seconds {:.1} answers {} errors {:?} refused {:?} ms {:?}", args[1], start.elapsed().as_secs_f64(), times.len(), errors, refused.lock().unwrap(), times);
}
