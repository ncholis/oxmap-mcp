//! Token estimation and greedy fitting of output into a token budget.

/// Rough token count: about four characters per token for code and English.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// Counts lines against a token budget.
#[derive(Debug)]
pub struct Budget {
    max: usize,
    used: usize,
}

impl Budget {
    pub fn new(max_tokens: usize) -> Self {
        Self {
            max: max_tokens,
            used: 0,
        }
    }

    /// Would `line` (plus its newline) fit?
    pub fn fits(&self, line: &str) -> bool {
        self.used + estimate_tokens(line) < self.max
    }

    /// Charges `line` if it fits. Returns whether it was charged.
    pub fn push(&mut self, line: &str) -> bool {
        if !self.fits(line) {
            return false;
        }
        self.used += estimate_tokens(line) + 1;
        true
    }

    /// Tokens spent so far.
    pub fn used(&self) -> usize {
        self.used
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_by_chars() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
    }

    #[test]
    fn stops_at_budget() {
        let mut b = Budget::new(10);
        assert!(b.push("12345678")); // 2 + 1
        assert!(b.push("12345678")); // 6
        assert!(b.push("12345678")); // 9
        assert!(!b.push("12345678"));
        assert_eq!(b.used(), 9);
    }
}
