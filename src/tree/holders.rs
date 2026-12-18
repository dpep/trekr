//! Which classes hold a module, and on which side (DEC-903).
//!
//! `self` in a module's method is whatever runs it: an instance of each
//! class whose ancestors hold the module, and each class whose class side
//! does — an `extend`, a concern's `ClassMethods`. The two halves are
//! indexed apart, so a caller asking only for includers pays for no class
//! side.

use super::{Fqn, Tree, public_name};
use std::collections::HashMap;

/// Every class with a module on one side, by that module: `classes` sorted
/// by name, and each module's holders as indices into it, ascending.
pub(super) struct Held {
    classes: Vec<String>,
    by_module: HashMap<Fqn, Vec<u32>>,
}

impl Held {
    fn of(&self, module: &str) -> Vec<String> {
        self.by_module
            .get(module)
            .map(|ids| {
                ids.iter()
                    .map(|&at| self.classes[at as usize].clone())
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl Tree {
    /// Each class that holds this module, with the side it holds it on:
    /// `false` for its instances, `true` for the class itself. Includers
    /// first, then extenders, each in name order.
    pub(crate) fn holders_of(&self, module: &str) -> Vec<(String, bool)> {
        let mut held: Vec<(String, bool)> = self
            .includers_of(module)
            .into_iter()
            .map(|class| (class, false))
            .collect();
        held.extend(self.extenders_of(module).into_iter().map(|c| (c, true)));
        held
    }

    /// The classes that mix in this module, directly or through another
    /// module: `holders_of`'s instance side.
    ///
    /// A module is never the receiver of a call written inside it — whatever
    /// includes it is. When the index knows exactly which class that is, the
    /// call has a determinate receiver after all, and this is how to find it.
    pub(crate) fn includers_of(&self, module: &str) -> Vec<String> {
        self.includers
            .get_or_init(|| {
                self.held(|class| {
                    self.ancestors(class)
                        .chain
                        .iter()
                        .filter(|a| a.as_str() != class)
                        .cloned()
                        .collect()
                })
            })
            .of(module)
    }

    /// The classes whose class side holds this module: `holders_of`'s
    /// class side.
    fn extenders_of(&self, module: &str) -> Vec<String> {
        self.extenders
            .get_or_init(|| {
                self.held(|class| {
                    self.chain_for(class, true, false)
                        .iter()
                        .filter(|(_, singleton)| !singleton)
                        .map(|(module, _)| Fqn::from(module))
                        .collect()
                })
            })
            .of(module)
    }

    /// Does one of these classes, on its side, have `other` — an owner and
    /// its side — ahead of `landing`, the owner a lookup from `self` found
    /// (or anywhere, when it found none)? A call on `self` in a module then
    /// runs on an object where Ruby finds `other`'s method first, though the
    /// module's own chain never names it. Behind the landing, it is shadowed.
    pub(crate) fn reaches_ahead(
        &self,
        holders: &[(String, bool)],
        other: (&str, bool),
        landing: Option<(&str, bool)>,
    ) -> bool {
        holders.iter().any(|(class, singleton)| {
            let chain = self.chain_for(class, *singleton, false);
            let at = |(name, side): (&str, bool)| {
                chain
                    .iter()
                    .position(|(a, s)| s == side && public_name(a) == public_name(name))
            };
            match (at(other), landing.map(at)) {
                (Some(other), Some(Some(landing))) => other < landing,
                (Some(_), _) => true,
                (None, _) => false,
            }
        })
    }

    /// Every class, indexed by each module `side` says it holds. Only
    /// classes: resolving a module receiver to another module would just
    /// move the problem.
    fn held(&self, side: impl Fn(&str) -> Vec<Fqn>) -> Held {
        let mut classes: Vec<String> = Vec::new();
        self.names.for_each(|fqn, entry| {
            if entry.kind() == "class" {
                classes.push(fqn.to_string());
            }
        });
        classes.sort();
        let mut by_module: HashMap<Fqn, Vec<u32>> = HashMap::new();
        for (at, class) in classes.iter().enumerate() {
            for module in side(class) {
                by_module.entry(module).or_default().push(at as u32);
            }
        }
        // In class order already; a module both included and prepended
        // is in a chain twice.
        for holders in by_module.values_mut() {
            holders.dedup();
        }
        Held { classes, by_module }
    }
}
