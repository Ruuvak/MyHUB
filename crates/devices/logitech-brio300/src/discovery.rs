//! How the Windows backend picks the topology node of an extension unit. The OS calls
//! are passed in, so the rules can be tested without a device.
//!
//! Every code is an `HRESULT` as `u32`. A node is "not this unit" only on the two "not
//! found" codes; any code that is not listed here stops the lookup.

const S_OK: u32 = 0;
const E_NOTIMPL: u32 = 0x8000_4001;
const ERROR_INVALID_FUNCTION: u32 = 0x8007_0001;
const ERROR_NOT_SUPPORTED: u32 = 0x8007_0032;
const ERROR_INSUFFICIENT_BUFFER: u32 = 0x8007_007A;
const ERROR_MORE_DATA: u32 = 0x8007_00EA;
const ERROR_NOT_FOUND: u32 = 0x8007_0490;
const ERROR_SET_NOT_FOUND: u32 = 0x8007_0492;

/// The reply to a length read (a GET without a buffer) says the property is there.
pub(crate) fn is_length_reply(code: u32) -> bool {
    matches!(code, S_OK | ERROR_MORE_DATA | ERROR_INSUFFICIENT_BUFFER)
}

fn is_not_here(code: u32) -> bool {
    matches!(code, ERROR_NOT_FOUND | ERROR_SET_NOT_FOUND)
}

/// The driver does not answer `SETSUPPORT` queries at all.
fn is_query_unavailable(code: u32) -> bool {
    matches!(
        code,
        E_NOTIMPL | ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED
    )
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Lookup {
    pub node: Option<u32>,
    /// Length of the discovery selector, when `node` is set.
    pub length: u32,
    /// `(node, code)` of every `SETSUPPORT` query.
    pub set_support: Vec<(u32, u32)>,
    /// `(node, code)` of every length read.
    pub length_get: Vec<(u32, u32)>,
    /// Why there is no node.
    pub problem: Option<&'static str>,
}

/// An unexpected code. Nothing may be sent after it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Abort {
    pub node: u32,
    pub step: &'static str,
    pub code: u32,
}

/// Asks every node whether it has the property set, then reads the length on the one
/// that does. Only when no node reports the set and some cannot answer the question is
/// the length read tried on those.
pub(crate) fn find_node(
    nodes: &[u32],
    mut set_support: impl FnMut(u32) -> u32,
    mut length_get: impl FnMut(u32) -> (u32, u32),
) -> Result<Lookup, Abort> {
    let mut lookup = Lookup::default();
    let mut supported = Vec::new();
    let mut unanswered = Vec::new();
    for &node in nodes {
        let code = set_support(node);
        lookup.set_support.push((node, code));
        if code == S_OK {
            supported.push(node);
        } else if is_query_unavailable(code) {
            unanswered.push(node);
        } else if !is_not_here(code) {
            return Err(Abort {
                node,
                step: "SETSUPPORT",
                code,
            });
        }
    }
    if supported.len() > 1 {
        lookup.problem = Some("more than one node has the property set");
        return Ok(lookup);
    }
    let candidates = if supported.is_empty() {
        unanswered
    } else {
        supported
    };

    let mut accepted = Vec::new();
    for node in candidates {
        let (code, length) = length_get(node);
        lookup.length_get.push((node, code));
        if is_length_reply(code) {
            accepted.push((node, length));
        } else if !is_not_here(code) {
            return Err(Abort {
                node,
                step: "length read",
                code,
            });
        }
    }
    match accepted[..] {
        [(node, length)] => {
            lookup.node = Some(node);
            lookup.length = length;
        }
        [] => lookup.problem = Some("no node has the property set"),
        _ => lookup.problem = Some("more than one node answers the length read"),
    }
    Ok(lookup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_node_with_the_set_gets_a_length_read() {
        let lookup = find_node(
            &[1, 2, 3],
            |node| {
                if node == 2 { S_OK } else { ERROR_SET_NOT_FOUND }
            },
            |node| {
                assert_eq!(node, 2);
                (ERROR_MORE_DATA, 4)
            },
        )
        .unwrap();
        assert_eq!((lookup.node, lookup.length), (Some(2), 4));
    }

    #[test]
    fn a_set_on_two_nodes_is_not_used() {
        let lookup = find_node(&[1, 2], |_| S_OK, |_| panic!("no length read")).unwrap();
        assert_eq!(lookup.node, None);
    }

    #[test]
    fn an_unexpected_code_stops_at_once() {
        let mut asked = Vec::new();
        let abort = find_node(
            &[1, 2, 3],
            |node| {
                asked.push(node);
                0x8007_001F
            },
            |_| panic!("no length read"),
        )
        .unwrap_err();
        assert_eq!((abort.node, abort.code), (1, 0x8007_001F));
        assert_eq!(asked, [1]);
    }
}
