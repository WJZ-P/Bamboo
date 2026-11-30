//! 官方 `CommandResponseTracker`：数一条命令改动了几个对象、累计返回值，再按「只有一个 /
//! 好几个」挑反馈。新加的 `/tag`、`/swing`、`/attribute` 等命令共用这一份。
//!
//! Official `CommandResponseTracker`: count how many elements a command touched, sum the
//! return value, and pick the single or multiple feedback. Shared by the newer commands
//! (`/tag`, `/swing`, `/attribute`, ...).

/// 官方 `CommandResponseTracker<Element>`。
///
/// Official `CommandResponseTracker<Element>`.
#[derive(Debug, Clone)]
pub(crate) struct Tracker<T> {
    total: i32,
    nonzero: i32,
    only_nonzero: Option<T>,
}

impl<T> Tracker<T> {
    pub(crate) fn new() -> Self {
        Self {
            total: 0,
            nonzero: 0,
            only_nonzero: None,
        }
    }

    /// 官方 `track(element, int)`：返回值累加（Java `int` 溢出回绕），非零元素数到恰好一个时
    /// 记下它。（官方另外数全部元素给 `ElementType.ALL` 用，这里的命令都用不到。）
    ///
    /// Official `track(element, int)`: the value is summed (Java `int` wrap-around), and
    /// the non-zero element count remembers the element while exactly one. (The official
    /// class also counts all elements for `ElementType.ALL`, which no command here uses.)
    pub(crate) fn track(&mut self, element: T, value: i32) {
        self.total = self.total.wrapping_add(value);
        if value != 0 {
            self.nonzero += 1;
            self.only_nonzero = (self.nonzero == 1).then_some(element);
        }
    }

    /// 官方 `track(element, boolean)`。
    ///
    /// Official `track(element, boolean)`.
    pub(crate) fn track_bool(&mut self, element: T, value: bool) {
        self.track(element, i32::from(value));
    }

    /// 官方 `totalValue()`：命令的返回值。
    ///
    /// Official `totalValue()`: the command's return value.
    pub(crate) fn total(&self) -> i32 {
        self.total
    }

    /// `ElementType.NON_ZERO` 的 `firstElement` 和 `elementCount`（`sendFeedback` 的缺省）。
    ///
    /// `firstElement` and `elementCount` for `ElementType.NON_ZERO` (the `sendFeedback`
    /// default).
    pub(crate) fn non_zero(&self) -> (Option<&T>, i32) {
        (self.only_nonzero.as_ref(), self.nonzero)
    }
}

#[cfg(test)]
mod tests {
    use super::Tracker;

    #[test]
    fn tracks_single_and_multiple_elements_like_the_official_class() {
        let mut tracker = Tracker::new();
        tracker.track('a', 0);
        assert_eq!(tracker.non_zero(), (None, 0));
        tracker.track('b', 3);
        assert_eq!(tracker.non_zero(), (Some(&'b'), 1));
        // 后面的零值不影响「只有一个非零元素」。
        // A later zero leaves the single non-zero element in place.
        tracker.track('c', 0);
        assert_eq!(tracker.non_zero(), (Some(&'b'), 1));
        tracker.track_bool('d', true);
        assert_eq!(tracker.non_zero(), (None, 2));
        assert_eq!(tracker.total(), 4);
        let mut wrapping = Tracker::new();
        wrapping.track((), i32::MAX);
        wrapping.track((), 1);
        assert_eq!(wrapping.total(), i32::MIN);
    }
}
