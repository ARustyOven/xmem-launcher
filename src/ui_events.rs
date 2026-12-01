//! Moves job events onto the UI thread. Views subscribe on the UI thread (in their `install`); the sink from
//! `sink()` posts each event with `slint::invoke_from_event_loop`, and `dispatch` hands it to every subscriber.
use std::cell::RefCell;
use std::rc::Rc;

use crate::events::{Event, EventSink};

type Subscriber = Rc<dyn Fn(&Event)>;

thread_local! {
    static SUBSCRIBERS: RefCell<Vec<Subscriber>> = const { RefCell::new(Vec::new()) };
}

/// Called for every event, on the UI thread, for the rest of the program.
pub fn subscribe(f: impl Fn(&Event) + 'static) {
    SUBSCRIBERS.with(|s| s.borrow_mut().push(Rc::new(f)));
}

/// Hands `event` to every subscriber. A subscriber may subscribe others; they see the next event.
pub fn dispatch(event: &Event) {
    let subscribers: Vec<Subscriber> = SUBSCRIBERS.with(|s| s.borrow().clone());
    for f in subscribers {
        f(event);
    }
}

/// The sink jobs send through.
pub fn sink() -> EventSink {
    EventSink::new(|event| {
        let _ = slint::invoke_from_event_loop(move || dispatch(&event));
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::JobId;
    use std::cell::Cell;

    #[test]
    fn every_subscriber_sees_each_event() {
        let count = Rc::new(Cell::new(0));
        for _ in 0..2 {
            let count = count.clone();
            subscribe(move |_| count.set(count.get() + 1));
        }
        dispatch(&Event::Line {
            job: JobId(1),
            text: "x".into(),
        });
        assert_eq!(count.get(), 2);
    }
}
