use crate::{Error, Result};
use std::{
    collections::VecDeque,
    net::IpAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

const MINUTE: Duration = Duration::from_secs(60);
const DAY: Duration = Duration::from_secs(86_400);

pub(crate) struct CrawlLimits {
    requests: Mutex<VecDeque<(Instant, Option<IpAddr>)>>,
    spend: Mutex<Spend>,
    daily_cap: u64,
}

#[derive(Default)]
struct Spend {
    committed: VecDeque<(Instant, u64)>,
    total: u64,
    pending: u64,
}

impl CrawlLimits {
    pub(crate) fn new(daily_cap: u64) -> Self {
        Self {
            requests: Mutex::default(),
            spend: Mutex::default(),
            daily_cap,
        }
    }

    pub(crate) fn request(&self, ip: Option<IpAddr>) -> Result<()> {
        let mut requests = self.requests.lock().unwrap();
        let now = Instant::now();
        while requests
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) >= MINUTE)
        {
            requests.pop_front();
        }
        let mut wait = Duration::ZERO;
        if requests.len() >= 60 {
            wait = MINUTE.saturating_sub(now.duration_since(requests[0].0));
        }
        let mut from_client = requests.iter().filter(|(_, address)| *address == ip);
        if let Some((oldest, _)) = from_client.next() {
            if from_client.count() >= 29 {
                wait = wait.max(MINUTE.saturating_sub(now.duration_since(*oldest)));
            }
        }
        if !wait.is_zero() {
            return Err(limited("Public crawl request limit reached.", wait));
        }
        requests.push_back((now, ip));
        Ok(())
    }

    pub(crate) fn reserve(&self, amount: u64) -> Result<SpendPermit<'_>> {
        let mut spend = self.spend.lock().unwrap();
        let now = Instant::now();
        while spend
            .committed
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) >= DAY)
        {
            let (_, expired) = spend.committed.pop_front().unwrap();
            spend.total -= expired;
        }
        let needed = u128::from(spend.total) + u128::from(spend.pending) + u128::from(amount);
        if needed > u128::from(self.daily_cap) {
            let mut excess = needed - u128::from(self.daily_cap);
            let mut wait = if amount > self.daily_cap {
                DAY
            } else {
                Duration::from_secs(1)
            };
            for &(at, paid) in &spend.committed {
                excess = excess.saturating_sub(u128::from(paid));
                if excess == 0 {
                    wait = DAY.saturating_sub(now.duration_since(at));
                    break;
                }
            }
            return Err(limited("Public crawl daily spend cap reached.", wait));
        }
        spend.pending += amount;
        Ok(SpendPermit {
            spend: &self.spend,
            amount,
        })
    }
}

pub(crate) struct SpendPermit<'a> {
    spend: &'a Mutex<Spend>,
    amount: u64,
}

impl SpendPermit<'_> {
    pub(crate) fn commit(mut self) {
        let mut spend = self.spend.lock().unwrap();
        spend.pending -= self.amount;
        spend.total += self.amount;
        spend.committed.push_back((Instant::now(), self.amount));
        self.amount = 0;
    }
}

impl Drop for SpendPermit<'_> {
    fn drop(&mut self) {
        self.spend.lock().unwrap().pending -= self.amount;
    }
}

fn limited(reason: &'static str, wait: Duration) -> Error {
    Error::RateLimited {
        reason,
        retry_after: (wait.as_secs() + u64::from(wait.subsec_nanos() != 0)).max(1),
    }
}
