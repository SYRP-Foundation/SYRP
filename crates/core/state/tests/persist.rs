//! WP-1.2-13 B1–B2. Exercise the text codecs through their public APIs.

use syrp_loop_api::ManualLoop;
use syrp_state::persist::{from_json, from_xml, to_json, to_json_string, to_xml};
use syrp_state::{StateErrorKind, Store};
use syrp_var::{Identifier, Var, XmlDocument, json};

fn id(name: &str) -> Identifier {
    Identifier::new(name)
}

#[test]
fn b1_attributes_are_text_and_element_order_survives() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let input = XmlDocument::parse(r#"<R>ignore<A x="a&amp;b"/>text<B><C/></B></R>"#).unwrap();
        let mut cursor = store.cursor();
        let root = from_xml(&store, mt, &input).unwrap();
        assert!(cursor.next().is_none());
        assert_eq!(store.num_children(&root).unwrap(), 2);
        let a = store.child(&root, 0).unwrap().unwrap();
        assert_eq!(
            store.property(&a, id("x")).unwrap().unwrap().as_str(),
            Some("a&b")
        );
        let z = id("z_last");
        let first = id("a_first");
        store.set_property(mt, &root, z, 1.5).unwrap();
        store.set_property(mt, &root, first, true).unwrap();
        let xml = to_xml(&store, &root).unwrap();
        assert_eq!(xml.attribute_name(0), Some("a_first"));
        assert_eq!(xml.string_attribute("z_last"), Some("1.5"));
        assert_eq!(
            xml.child_elements()
                .map(|e| e.tag_name())
                .collect::<Vec<_>>(),
            ["A", "B"]
        );
        assert!(xml.child_by_name("B").unwrap().child_by_name("C").is_some());
        let copy = from_xml(&store, mt, &xml).unwrap();
        for (key, value) in [(z, Var::from(1.5)), (first, Var::from(true))] {
            assert_eq!(
                store.property(&copy, key).unwrap().unwrap().as_str(),
                Some(value.to_text().as_str())
            );
        }
        assert!(store.parent(&copy).unwrap().is_none());
    });
}

#[test]
fn b1_rejects_invalid_names_and_complex_values() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let invalid = store.create(mt, id("bad tag"));
        assert_eq!(
            to_xml(&store, &invalid).unwrap_err().kind(),
            StateErrorKind::InvalidXmlName
        );
        let root = store.create(mt, id("R"));
        let child = store.create(mt, id("C"));
        store.add_child(mt, &root, &child, None).unwrap();
        store.set_property(mt, &child, id("bad key"), 1).unwrap();
        assert_eq!(
            to_xml(&store, &root).unwrap_err().kind(),
            StateErrorKind::InvalidXmlName
        );
        store.remove_property(mt, &child, id("bad key")).unwrap();
        for value in [
            Var::from(vec![Var::from(1)]),
            Var::new_object(),
            Var::from_bytes([42]),
        ] {
            store.set_property(mt, &child, id("x"), value).unwrap();
            assert_eq!(
                to_xml(&store, &root).unwrap_err().kind(),
                StateErrorKind::UnsupportedXmlValue
            );
        }
    });
}

#[test]
fn b2_json_layout_types_and_detached_read() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let [r,a,b,c] = ["R","A","B","C"].map(|name|store.create(mt,id(name)));
        for (parent,child) in [(&r,&a),(&r,&b),(&a,&c)] {
            store.add_child(mt,parent,child,None).unwrap();
        }
        let values = [
            (id("zz"), Var::from(i64::MAX)),
            (id("y"), Var::from(2.0)),
            (id("aa"), Var::from(true)),
            (id("arr"), json::parse(r#"[1,"two",null]"#).unwrap()),
        ];
        for (key,value) in &values {
            store.set_property(mt,&r,*key,value.clone()).unwrap();
        }
        let compact = to_json_string(&store,&r,json::Format::Compact).unwrap();
        assert!(compact.contains(r#""properties":{"aa":true,"arr":[1,"two",null],"y":2.0,"zz":9223372036854775807},"children":[1,2]"#));
        assert!(compact.contains(r#"{"type":"A","properties":{},"children":[3]}"#));
        let pretty = to_json_string(&store,&r,json::Format::Pretty).unwrap();
        assert!(pretty.contains('\n'));
        let mut cursor = store.cursor();
        let copy = from_json(&store,mt,&json::parse(&pretty).unwrap()).unwrap();
        assert!(cursor.next().is_none());
        assert_ne!(copy,r);
        assert!(store.is_equivalent(&r,&copy).unwrap());
        assert!(store.parent(&copy).unwrap().is_none());
        for (key,value) in values {
            assert!(store.property(&copy,key).unwrap().unwrap().eq_same_type(&value));
        }
        let first = store.child(&copy,0).unwrap().unwrap();
        assert_eq!(store.parent(&first).unwrap().unwrap(),copy);
        drop(copy);
        assert!(store.parent(&first).unwrap().is_none());
        drop(first);
        assert_eq!(store.live_nodes(),4);
    });
}

#[test]
fn b2_invalid_layout_never_installs_partial_nodes() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let existing = store.create(mt, id("existing"));
        let mut cursor = store.cursor();
        let leaf = r#"{"type":"N","properties":{},"children":[]}"#;
        for text in [
            "[]".to_owned(),
            "{}".to_owned(),
            "[{}]".to_owned(),
            format!("[{leaf},{leaf}]"),
            r#"[{"type":"R","properties":{},"children":[1]},{}]"#.to_owned(),
            r#"[{"type":"R","properties":[],"children":[]}]"#.to_owned(),
            r#"[{"type":"R","properties":{},"children":[],"other":1}]"#.to_owned(),
        ] {
            assert_eq!(
                from_json(&store, mt, &json::parse(&text).unwrap())
                    .unwrap_err()
                    .kind(),
                StateErrorKind::InvalidJsonTree
            );
        }
        for links in ["0", "1,1", "2", "-1", "1.0", "true", r#""1""#] {
            let text = format!(r#"[{{"type":"R","properties":{{}},"children":[{links}]}},{leaf}]"#);
            assert_eq!(
                from_json(&store, mt, &json::parse(&text).unwrap())
                    .unwrap_err()
                    .kind(),
                StateErrorKind::InvalidJsonTree
            );
        }
        assert!(cursor.next().is_none());
        assert_eq!(store.live_nodes(), 1);
        assert_eq!(store.node_type(&existing).unwrap(), id("existing"));
    });
}

#[test]
fn b2_nested_binary_and_cycles_are_errors() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        let obj = Var::new_object();
        store
            .set_property(mt, &root, id("value"), obj.clone())
            .unwrap();
        let data = to_json(&store, &root).unwrap();
        let object = obj.as_object().unwrap();
        object.set_property(id("nested"), Var::from(vec![Var::from_bytes([1, 2])]));
        assert_eq!(
            to_json(&store, &root).unwrap_err().kind(),
            StateErrorKind::BinaryJsonValue
        );
        assert_eq!(
            from_json(&store, mt, &data).unwrap_err().kind(),
            StateErrorKind::BinaryJsonValue
        );
        object.set_property(id("nested"), obj.clone());
        assert_eq!(
            to_json(&store, &root).unwrap_err().kind(),
            StateErrorKind::JsonTooDeep
        );
        object.remove_property(id("nested"));
        assert_eq!(
            to_json(&Store::new(), &root).unwrap_err().kind(),
            StateErrorKind::ForeignNode
        );
        assert_eq!(
            to_xml(&Store::new(), &root).unwrap_err().kind(),
            StateErrorKind::ForeignNode
        );
    });
}

#[test]
fn b5_deep_xml_and_json_round_trips() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let name = id("N");
        let mut root = store.create(mt, name);
        for _ in 1..100_000 {
            let parent = store.create(mt, name);
            store.add_child(mt, &parent, &root, None).unwrap();
            root = parent;
        }
        let copy = from_xml(&store, mt, &to_xml(&store, &root).unwrap()).unwrap();
        assert!(store.is_equivalent(&root, &copy).unwrap());
        drop(copy);
        let text = to_json_string(&store, &root, json::Format::Compact).unwrap();
        let copy = from_json(&store, mt, &json::parse(&text).unwrap()).unwrap();
        assert!(store.is_equivalent(&root, &copy).unwrap());
        drop((copy, root));
        assert_eq!(store.live_nodes(), 0);
    });
}
