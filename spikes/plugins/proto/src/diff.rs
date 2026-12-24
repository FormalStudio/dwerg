use serde::{Deserialize, Serialize};

use crate::Node;

/// `path` holds child indexes from the root. Ops apply in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Op {
    /// Everything but the children; `node.children` is empty.
    Set {
        path: Vec<u32>,
        node: Node,
    },
    Replace {
        path: Vec<u32>,
        node: Node,
    },
    Insert {
        path: Vec<u32>,
        at: u32,
        node: Node,
    },
    Remove {
        path: Vec<u32>,
        at: u32,
    },
}

pub fn diff(old: &Node, new: &Node) -> Vec<Op> {
    let mut ops = Vec::new();
    walk(old, new, &mut Vec::new(), &mut ops);
    ops
}

fn same_slot(old: &Node, new: &Node) -> bool {
    old.kind == new.kind && old.key == new.key
}

fn walk(old: &Node, new: &Node, path: &mut Vec<u32>, ops: &mut Vec<Op>) {
    if !same_slot(old, new) {
        ops.push(Op::Replace { path: path.clone(), node: new.clone() });
        return;
    }
    if old.text != new.text || old.on != new.on || old.action != new.action {
        let node = Node {
            kind: new.kind,
            key: new.key.clone(),
            text: new.text.clone(),
            on: new.on,
            action: new.action.clone(),
            children: Vec::new(),
        };
        ops.push(Op::Set { path: path.clone(), node });
    }
    let (a, b) = (&old.children, &new.children);
    let head = a.iter().zip(b).take_while(|(a, b)| same_slot(a, b)).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(a, b)| same_slot(a, b)).count();
    for (index, (a, b)) in a.iter().zip(b).take(head).enumerate() {
        path.push(index as u32);
        walk(a, b, path, ops);
        path.pop();
    }
    for _ in head..a.len() - tail {
        ops.push(Op::Remove { path: path.clone(), at: head as u32 });
    }
    for (index, node) in b.iter().enumerate().take(b.len() - tail).skip(head) {
        ops.push(Op::Insert { path: path.clone(), at: index as u32, node: node.clone() });
    }
    for offset in 0..tail {
        let index = b.len() - tail + offset;
        path.push(index as u32);
        walk(&a[a.len() - tail + offset], &b[index], path, ops);
        path.pop();
    }
}

/// Refuses an op that does not fit the tree: a runner's word is not trusted.
pub fn apply(root: &mut Node, op: Op) -> Result<(), &'static str> {
    match op {
        Op::Set { path, node } => {
            let target = at(root, &path)?;
            let children = std::mem::take(&mut target.children);
            *target = Node { children, ..node };
        }
        Op::Replace { path, node } => *at(root, &path)? = node,
        Op::Insert { path, at: index, node } => {
            let children = &mut at(root, &path)?.children;
            if index as usize > children.len() {
                return Err("insert past the end");
            }
            children.insert(index as usize, node);
        }
        Op::Remove { path, at: index } => {
            let children = &mut at(root, &path)?.children;
            if index as usize >= children.len() {
                return Err("remove past the end");
            }
            children.remove(index as usize);
        }
    }
    Ok(())
}

fn at<'a>(root: &'a mut Node, path: &[u32]) -> Result<&'a mut Node, &'static str> {
    path.iter().try_fold(root, |node, index| node.children.get_mut(*index as usize).ok_or("no such node"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kind::{Label, List, Row};

    fn list(keys: &str) -> Node {
        Node::new(Row)
            .child(Node::new(List).children(keys.chars().map(|key| Node::new(Label).key(key).text(key.to_string()))))
    }

    #[test]
    fn applying_the_diff_gives_the_new_tree() {
        for (from, to) in [("", "abc"), ("abc", ""), ("abc", "xabc"), ("abc", "ac"), ("abcd", "axyd"), ("ab", "ba")] {
            let (mut old, new) = (list(from), list(to));
            for op in diff(&old, &new) {
                apply(&mut old, op).unwrap();
            }
            assert_eq!(old, new, "{from} to {to}");
        }
    }

    #[test]
    fn a_changed_label_is_one_op() {
        let old = Node::new(Row).child(Node::new(Label).text("1s"));
        let new = Node::new(Row).child(Node::new(Label).text("2s"));
        assert_eq!(diff(&old, &new).len(), 1);
    }

    #[test]
    fn an_op_outside_the_tree_is_refused() {
        let mut tree = list("ab");
        assert!(apply(&mut tree, Op::Remove { path: vec![0], at: 9 }).is_err());
        assert!(apply(&mut tree, Op::Set { path: vec![7, 7], node: Node::new(Label) }).is_err());
    }
}
