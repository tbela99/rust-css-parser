//! Port of `src/parser/declaration/shorthands/index.ts`.

pub mod grammar;
pub mod model;

use model::ShorthandModel;
use std::rc::Rc;

/// the shorthands whose values are lists or are positional: they are computed with the grammar of their configuration,
/// see [`model`] (`ModelMap`)
const SHORTHANDS: [&str; 16] = [
    "background",
    "transition",
    "animation",
    "font",
    "container",
    "grid-area",
    "border-image",
    "mask-border",
    "mask",
    "view-timeline",
    "scroll-timeline",
    "-webkit-text-stroke",
    "-webkit-mask-box-image",
    "animation-range",
    "font-synthesis",
    "offset",
];

/// the model of a group of declarations. `group`: the shorthand of the group
pub fn model_for(group: &'static str) -> Option<Rc<ShorthandModel>> {
    if SHORTHANDS.contains(&group) {
        Some(grammar::model_of(group))
    } else {
        None
    }
}
