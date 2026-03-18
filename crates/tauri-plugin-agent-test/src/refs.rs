//! Ref registry — maps stable DOM path fingerprints ↔ short element refs.
//!
//! Refs are assigned lazily on first `assign` call for a given path.
//! `invalidate` clears all refs (call this on page navigation) and bumps
//! the generation counter so callers can detect stale refs.

use std::collections::HashMap;

pub struct RefRegistry {
    path_to_ref: HashMap<String, String>,
    ref_to_path: HashMap<String, String>,
    counter: u64,
    generation: u64,
}

impl Default for RefRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl RefRegistry {
    pub fn new() -> Self {
        Self {
            path_to_ref: HashMap::new(),
            ref_to_path: HashMap::new(),
            counter: 0,
            generation: 0,
        }
    }

    /// Assign or retrieve a stable ref for a DOM element path.
    pub fn assign(&mut self, path: &str) -> String {
        if let Some(existing) = self.path_to_ref.get(path) {
            return existing.clone();
        }
        self.counter += 1;
        let ref_id = format!("e{}", self.counter);
        self.path_to_ref.insert(path.to_string(), ref_id.clone());
        self.ref_to_path.insert(ref_id.clone(), path.to_string());
        ref_id
    }

    /// Look up the path for a given ref (used by click/fill tools in US-004).
    #[allow(dead_code)]
    pub fn lookup(&self, ref_id: &str) -> Option<&str> {
        self.ref_to_path.get(ref_id).map(|s| s.as_str())
    }

    /// Invalidate all refs (e.g., on page navigation — used by navigate tool in US-005).
    #[allow(dead_code)]
    pub fn invalidate(&mut self) {
        self.path_to_ref.clear();
        self.ref_to_path.clear();
        self.generation += 1;
    }

    #[allow(dead_code)]
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_assign_new_path_returns_unique_ref() {
        let mut reg = RefRegistry::new();
        let r1 = reg.assign("body > div[0] > button[0]");
        let r2 = reg.assign("body > div[0] > input[0]");
        assert_ne!(r1, r2);
        assert!(r1.starts_with('e'));
        assert!(r2.starts_with('e'));
    }

    #[test]
    fn test_assign_same_path_returns_same_ref() {
        let mut reg = RefRegistry::new();
        let path = "body > main > button[0]";
        let r1 = reg.assign(path);
        let r2 = reg.assign(path);
        assert_eq!(r1, r2);
    }

    #[test]
    fn test_lookup_returns_path() {
        let mut reg = RefRegistry::new();
        let path = "body > nav > a[0]";
        let ref_id = reg.assign(path);
        assert_eq!(reg.lookup(&ref_id), Some(path));
    }

    #[test]
    fn test_lookup_unknown_ref_returns_none() {
        let reg = RefRegistry::new();
        assert_eq!(reg.lookup("e999"), None);
    }

    #[test]
    fn test_invalidate_clears_all_refs() {
        let mut reg = RefRegistry::new();
        let ref_id = reg.assign("body > button[0]");
        reg.invalidate();
        // After invalidation the old ref should not resolve.
        assert_eq!(reg.lookup(&ref_id), None);
        // New assignments start fresh.
        let new_ref = reg.assign("body > button[0]");
        assert!(new_ref.starts_with('e'));
    }

    #[test]
    fn test_generation_increments_on_invalidate() {
        let mut reg = RefRegistry::new();
        assert_eq!(reg.generation(), 0);
        reg.invalidate();
        assert_eq!(reg.generation(), 1);
        reg.invalidate();
        assert_eq!(reg.generation(), 2);
    }

    #[test]
    fn test_generation_stable_without_invalidate() {
        let mut reg = RefRegistry::new();
        reg.assign("body > div");
        reg.assign("body > span");
        assert_eq!(reg.generation(), 0);
    }

    #[test]
    fn test_multiple_paths_get_sequential_refs() {
        let mut reg = RefRegistry::new();
        let r1 = reg.assign("body > a[0]");
        let r2 = reg.assign("body > a[1]");
        let r3 = reg.assign("body > a[2]");
        assert_eq!(r1, "e1");
        assert_eq!(r2, "e2");
        assert_eq!(r3, "e3");
    }
}
