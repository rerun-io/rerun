//! Generate the markdown files shown at <https://rerun.com/docs/reference/types>.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use camino::{Utf8Path, Utf8PathBuf};
use itertools::Itertools as _;

use crate::codegen::common::{ExampleInfo, SnippetId};
use crate::codegen::{Target, autogen_warning};
use crate::objects::{FieldKind, ViewReference};
use crate::{
    AtomicDataType, CodeGenerator, DocsAttr, GeneratedFiles, Object, ObjectField, ObjectKind,
    Objects, Reporter, RerunAttr, Type,
};

/// Like [`writeln!`], but without a [`Result`].
macro_rules! putln {
    ($o:ident) => ( { writeln!($o).ok(); } );
    ($o:ident, $($tt:tt)*) => ( { writeln!($o, $($tt)*).unwrap(); } );
}

/// Hand-written guide pages, one per view, inlined into the generated view page after its description.
///
/// Lives next to the generated `views/` folder at the same depth, so relative links in a guide resolve
/// the same way from the guide file and from the generated page.
/// File names start with `_`, and each guide must carry `hidden: true` so the sidebar does not list it as a page.
/// The guide stays reachable at its own URL.
pub const VIEW_GUIDES_DIR: &str = "_view_guides";

/// How the archetype index marks an archetype that has the `visualizer_none` attribute.
const NO_VISUALIZER_NOTE: &str = "no visualizer of its own";

pub struct DocsCodeGenerator {
    docs_dir: Utf8PathBuf,
}

impl DocsCodeGenerator {
    pub fn new(docs_dir: impl Into<Utf8PathBuf>) -> Self {
        Self {
            docs_dir: docs_dir.into(),
        }
    }
}

type ViewsPerArchetype = BTreeMap<String, Vec<ViewReference>>;

impl CodeGenerator for DocsCodeGenerator {
    fn generate(
        &mut self,
        reporter: &Reporter,
        objects: &Objects,
        type_registry: &crate::TypeRegistry,
    ) -> GeneratedFiles {
        re_tracing::profile_function!();

        let mut files_to_write = GeneratedFiles::default();

        // Gather view type mapping per object.
        let views_per_archetype = collect_view_types_per_archetype(objects);

        let (mut archetypes, mut components, mut encodings, mut views) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());

        let view_guides_dir = self.docs_dir.join(VIEW_GUIDES_DIR);
        let mut unused_view_guides = list_view_guides(reporter, &view_guides_dir);

        for object in objects.values() {
            if !object.has_website_page() {
                continue;
            }

            match object.kind {
                ObjectKind::Encoding => encodings.push(object),
                ObjectKind::Component => components.push(object),
                ObjectKind::Archetype => archetypes.push(object),
                ObjectKind::View => views.push(object),
            }

            let guide = if object.kind == ObjectKind::View {
                let guide_path = view_guides_dir.join(format!("_{}.md", object.snake_case_name()));
                unused_view_guides.remove(&guide_path);
                read_view_guide(reporter, object, &guide_path)
            } else {
                None
            };

            let page = object_page(
                reporter,
                objects,
                object,
                type_registry,
                &views_per_archetype,
                guide.as_deref(),
            );
            let path = self.docs_dir.join(format!(
                "{}/{}.md",
                object.kind.plural_snake_case(),
                object.snake_case_name()
            ));
            files_to_write.insert(path, page);
        }

        let archetypes_prelude = format!(
            r"An archetype is a named set of semantically related components.
`Points3D`, for example, groups positions, colors, and radii into a point cloud.
The name is stored with the data, and the Viewer uses it to choose how to show that data by default.
See [Components and archetypes](../../data-model/components-and-archetypes.md) for how they work and how to pick one.

This page lists all built-in archetypes.
Most of them have a visualizer of their own.
Those marked _{NO_VISUALIZER_NOTE}_ are drawn through another archetype, or are not drawn at all."
        );

        for (kind, order, prelude, kind_objects) in [
            (
                ObjectKind::Archetype,
                1,
                archetypes_prelude.as_str(),
                &archetypes,
            ),
            (
                ObjectKind::Component,
                2,
                r"Components are the fundamental unit of logging in Rerun. This page lists all built-in components.

An entity can only ever contain a single array of any given component type.
If you log the same component several times on an entity, the last value (or array of values) will overwrite the previous.

For more information on the relationship between **archetypes** and **components**, check out the concept page
on [Components and archetypes](../../data-model/components-and-archetypes.md).",
                &components,
            ),
            (
                ObjectKind::Encoding,
                3,
                r"Data types are the lowest layer of the data model hierarchy. They are re-usable types used by the components.",
                &encodings,
            ),
            (
                ObjectKind::View,
                4,
                r"Views are the panels shown in the viewer's viewport and the primary means of inspecting & visualizing previously logged data. This page lists all built-in views.",
                &views,
            ),
        ] {
            let page = index_page(reporter, objects, kind, order, prelude, kind_objects);
            let path = self
                .docs_dir
                .join(format!("{}.md", kind.plural_snake_case()));
            files_to_write.insert(path, page);
        }

        for path in unused_view_guides {
            reporter.error(
                path.as_str(),
                "",
                "View guide has no matching view; name it `_<view>.md` after the generated view page",
            );
        }

        files_to_write
    }
}

/// All markdown files in `dir`, or none when it does not exist.
fn list_view_guides(reporter: &Reporter, dir: &Utf8Path) -> BTreeSet<Utf8PathBuf> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return BTreeSet::new(),
        Err(err) => {
            reporter.error(dir.as_str(), "", format!("Cannot list view guides: {err}"));
            return BTreeSet::new();
        }
    };
    let mut guides = BTreeSet::new();
    for entry in entries {
        let path = match entry.map(|entry| Utf8PathBuf::try_from(entry.path())) {
            Ok(Ok(path)) => path,
            Ok(Err(err)) => {
                reporter.error(
                    dir.as_str(),
                    "",
                    format!("View guide path is not UTF-8: {err}"),
                );
                continue;
            }
            Err(err) => {
                reporter.error(dir.as_str(), "", format!("Cannot list view guides: {err}"));
                continue;
            }
        };
        if path.extension() == Some("md") {
            guides.insert(path);
        }
    }
    guides
}

/// The body of the view guide at `path` without its frontmatter, or `None` when there is no guide.
fn read_view_guide(reporter: &Reporter, view: &Object, path: &Utf8Path) -> Option<String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            reporter.error(
                path.as_str(),
                &view.fqname,
                format!("Cannot read view guide: {err}"),
            );
            return None;
        }
    };
    let Some((frontmatter, body)) = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
    else {
        reporter.error(path.as_str(), &view.fqname, "View guide has no frontmatter");
        return None;
    };
    if !frontmatter
        .lines()
        .any(|line| line.trim() == "hidden: true")
    {
        reporter.error(
            path.as_str(),
            &view.fqname,
            "View guide lacks `hidden: true` in its frontmatter: without it the website lists the guide as a page of its own",
        );
    }
    Some(body.trim().to_owned())
}

fn collect_view_types_per_archetype(objects: &Objects) -> ViewsPerArchetype {
    let mut view_types_per_object = ViewsPerArchetype::new();
    for object in objects.objects.values() {
        if let Some(view_types) = object.archetype_view_types() {
            view_types_per_object.insert(object.fqname.clone(), view_types);
        }
    }

    view_types_per_object
}

fn index_page(
    reporter: &Reporter,
    all_objects: &Objects,
    kind: ObjectKind,
    order: u64,
    prelude: &str,
    objects: &[&Object],
) -> String {
    let mut page = String::new();

    // Sort the (long, generated) child type pages alphabetically in the
    // side nav rather than requiring an explicit `order` on each one.
    write_frontmatter(
        &mut page,
        kind.plural_name(),
        Some(order),
        Some("alphabetical"),
        &[],
    );
    putln!(page);
    putln!(page, "{prelude}");
    putln!(page);

    let mut any_category = false;
    for (category, objects) in &objects
        .iter()
        .sorted_by(|a, b| {
            // Put other category last.
            if a.doc_category().is_none() {
                std::cmp::Ordering::Greater
            } else if b.doc_category().is_none() {
                std::cmp::Ordering::Less
            } else {
                a.doc_category().cmp(&b.doc_category())
            }
        })
        .chunk_by(|o| o.doc_category())
    {
        if category.is_some() {
            any_category = true;
        }
        if let Some(category) = category.or_else(|| {
            if any_category {
                Some("Other".to_owned())
            } else {
                None
            }
        }) {
            putln!(page, "## {category}");
        }
        putln!(page);

        for object in objects.sorted_by_key(|object| &object.name) {
            let deprecation_note = if object.is_deprecated() {
                "⚠️ _deprecated_ "
            } else {
                ""
            };

            let visualizer_note = if object.is_attr_set(RerunAttr::VisualizerNone) {
                format!(" _({NO_VISUALIZER_NOTE})_")
            } else {
                String::new()
            };

            putln!(
                page,
                "* {deprecation_note}[`{}`]({}/{}.md): {}{visualizer_note}",
                object.name,
                object.kind.plural_snake_case(),
                object.snake_case_name(),
                object
                    .docs
                    .first_line(reporter, all_objects, Target::WebDocsMarkdown)
                    .unwrap_or_default(),
            );
        }
        putln!(page);
    }

    page
}

fn object_page(
    reporter: &Reporter,
    objects: &Objects,
    object: &Object,
    type_registry: &crate::TypeRegistry,
    views_per_archetype: &ViewsPerArchetype,
    guide: Option<&str>,
) -> String {
    let top_level_docs = object
        .docs
        .lines_for(reporter, objects, Target::WebDocsMarkdown);

    if top_level_docs.is_empty() {
        reporter.error(&object.virtpath, &object.fqname, "Undocumented object");
    }

    let examples = &object.docs.only_lines_tagged("example");
    let examples = examples
        .iter()
        .map(|line| ExampleInfo::parse(line))
        .collect::<Vec<_>>();

    let mut page = String::new();

    let title = if object.is_deprecated() {
        format!("{} (deprecated)", object.name)
    } else {
        object.name.clone()
    };

    let keywords = object
        .try_get_attr::<String>(DocsAttr::Keywords)
        .unwrap_or_default();
    let keywords = keywords
        .split(',')
        .map(str::trim)
        .filter(|keyword| !keyword.is_empty())
        .collect::<Vec<_>>();
    write_frontmatter(&mut page, &title, None, None, &keywords);
    if guide.is_some() {
        putln!(
            page,
            "<!-- The guide after the description comes from `{VIEW_GUIDES_DIR}/_{}.md`: edit it there. -->",
            object.snake_case_name()
        );
    }
    putln!(page);

    if let Some(docline_summary) = object.state.docline_summary() {
        page.push_str(&docline_summary);
        putln!(page);
    }

    for line in top_level_docs {
        putln!(page, "{line}");
    }
    putln!(page);

    if let Some(guide) = guide {
        putln!(page, "{guide}");
        putln!(page);
    }

    match object.kind {
        ObjectKind::Encoding | ObjectKind::Component => {
            write_fields(reporter, objects, &mut page, object);
        }
        ObjectKind::Archetype => {
            write_archetype_fields(objects, &mut page, object, views_per_archetype);
        }
        ObjectKind::View => {
            write_view_properties(reporter, objects, &mut page, object);
        }
    }

    if matches!(object.kind, ObjectKind::Encoding | ObjectKind::Component) {
        let datatype = &type_registry.get(&object.fqname);
        putln!(page);
        putln!(page, "## Arrow datatype");
        putln!(page, "```");
        super::datatype_docs(&mut page, datatype);
        putln!(page);
        putln!(page, "```");
    }

    putln!(page);
    putln!(page, "## API reference links");
    list_links(&mut page, object);

    putln!(page);
    write_example_list(&mut page, &examples);

    match object.kind {
        ObjectKind::Encoding | ObjectKind::Component => {
            putln!(page);
            write_used_by(&mut page, reporter, objects, object);
        }
        ObjectKind::Archetype => {
            if examples.is_empty() {
                if object.virtpath.starts_with("//testing") {
                    // do nothing
                } else if object.virtpath.starts_with("//archetypes") {
                    // actual public archetypes: hard error
                    reporter.error(&object.virtpath, &object.fqname, "No examples");
                } else {
                    // Everything else: warn about missing examples without failing codegen.
                    reporter.warn(&object.virtpath, &object.fqname, "No examples");
                }
            }
        }
        ObjectKind::View => {
            putln!(page);
            write_visualized_archetypes(reporter, objects, &mut page, object, views_per_archetype);
        }
    }

    page
}

fn list_links(page: &mut String, object: &Object) {
    if object.kind == ObjectKind::View {
        // More complicated link due to scope
        putln!(
            page,
            " * 🐍 [Python API docs for `{}`](https://ref.rerun.io/docs/python/stable/{}_{}#rerun.{}.{}.{})",
            object.name,
            object.scope().unwrap_or_default(),
            object.kind.plural_snake_case(),
            object.scope().unwrap_or_default(),
            object.kind.plural_snake_case(),
            object.name
        );
    } else {
        let cpp_link = if object.is_enum() {
            // Can't link to enums directly 🤷
            format!(
                "https://ref.rerun.io/docs/cpp/stable/namespacererun_1_1{}.html",
                object.kind.plural_snake_case()
            )
        } else {
            // `_1` is doxygen's replacement for ':'
            // https://github.com/doxygen/doxygen/blob/Release_1_9_8/src/util.cpp#L3532
            format!(
                "https://ref.rerun.io/docs/cpp/stable/structrerun_1_1{}_1_1{}.html",
                object.kind.plural_snake_case(),
                object.name
            )
        };

        // In alphabetical order by language.
        putln!(
            page,
            " * 🌊 [C++ API docs for `{}`]({cpp_link})",
            object.name,
        );

        putln!(
            page,
            " * 🐍 [Python API docs for `{}`](https://ref.rerun.io/docs/python/stable/{}#rerun.{}.{})",
            object.name,
            object.module_name().replace('/', "_"), // E.g. `blueprint_archetypes`
            object.module_name().replace('/', "."), // E.g. `blueprint.archetypes`
            object.name
        );

        putln!(
            page,
            " * 🦀 [Rust API docs for `{}`](https://docs.rs/rerun/latest/rerun/{}/{}.{}.html)",
            object.name,
            object.kind.plural_snake_case(),
            if object.is_struct() { "struct" } else { "enum" },
            object.name,
        );
    }
}

fn write_frontmatter(
    o: &mut String,
    title: &str,
    order: Option<u64>,
    sort_children: Option<&str>,
    keywords: &[&str],
) {
    putln!(o, "---");
    putln!(o, "title: {title:?}");
    if !keywords.is_empty() {
        putln!(o, "keywords: {keywords:?}");
    }
    if let Some(order) = order {
        // The order is used to sort `rerun.com/docs` side navigation
        putln!(o, "order: {order}");
    }
    if let Some(sort_children) = sort_children {
        // Sorts this page's children in the `rerun.com/docs` side navigation,
        // overriding their individual `order`. Used here to keep the long,
        // generated type lists alphabetical without stamping an `order` on
        // every single page.
        putln!(o, "sort_children: {sort_children}");
    }
    putln!(o, "---");
    // Can't put the autogen warning before the frontmatter, stuff breaks down then.
    putln!(o, "<!-- {} -->", autogen_warning!());
}

fn write_fields(reporter: &Reporter, objects: &Objects, o: &mut String, object: &Object) {
    if object.fields.is_empty() {
        return;
    }

    fn type_info(objects: &Objects, ty: &Type) -> String {
        fn atomic(name: &str) -> String {
            format!("`{name}`")
        }

        match ty {
            Type::Atomic(AtomicDataType::Null) => unreachable!("Should be handled elsewhere"),

            // We use explicit, arrow-like names:
            Type::Atomic(AtomicDataType::UInt8) => atomic("UInt8"),
            Type::Atomic(AtomicDataType::UInt16) => atomic("UInt16"),
            Type::Atomic(AtomicDataType::UInt32) => atomic("UInt32"),
            Type::Atomic(AtomicDataType::UInt64) => atomic("UInt64"),
            Type::Atomic(AtomicDataType::Int8) => atomic("Int8"),
            Type::Atomic(AtomicDataType::Int16) => atomic("Int16"),
            Type::Atomic(AtomicDataType::Int32) => atomic("Int32"),
            Type::Atomic(AtomicDataType::Int64) => atomic("Int64"),
            Type::Atomic(AtomicDataType::Boolean) => atomic("Boolean"),
            Type::Atomic(AtomicDataType::Float16) => atomic("Float16"),
            Type::Atomic(AtomicDataType::Float32) => atomic("Float32"),
            Type::Atomic(AtomicDataType::Float64) => atomic("Float64"),
            Type::Binary => atomic("Binary"),
            Type::Utf8 => atomic("Utf8"),

            Type::FixedSizeList { elem_type, length } => {
                format!("{length}x {}", type_info(objects, elem_type))
            }
            Type::List { elem_type } => {
                format!("List of {}", type_info(objects, elem_type))
            }
            Type::Object { fqname } => {
                let ty = objects.get(fqname).unwrap();
                format!(
                    "[`{}`](../{}/{}.md)",
                    ty.name,
                    ty.kind.plural_snake_case(),
                    ty.snake_case_name()
                )
            }
        }
    }

    if object.is_arrow_transparent() {
        assert!(object.is_struct());
        assert_eq!(object.fields.len(), 1);
        let field_type = &object.fields[0].typ;
        if object.kind == ObjectKind::Component && matches!(field_type, Type::Object { .. }) {
            putln!(o, "## Rerun encoding");
            putln!(o, "{}", type_info(objects, field_type));
            putln!(o);
        } else {
            // The arrow datatype section covers it
        }
        return; // This is just a wrapper type, so don't show the "Fields" section
    }

    let mut fields = Vec::new();
    for field in &object.fields {
        let mut field_string = format!("#### `{}`", field.name);

        if let Some(enum_or_union_variant_value) = field.enum_or_union_variant_value {
            if let Some(enum_integer_type) = object.enum_integer_type() {
                write!(
                    field_string,
                    " = {}",
                    enum_integer_type.format_value(enum_or_union_variant_value)
                )
                .ok();
            } else {
                write!(field_string, " = {enum_or_union_variant_value}").ok();
            }
        }
        field_string.push('\n');

        if !object.is_enum() {
            field_string.push_str("Type: ");
            if field.typ.is_unit() {
                field_string.push_str("`null`");
            } else {
                if !field.is_nullable {
                    // This follows the notation set by arrow-rs.
                    // If we change this, we should probably change
                    // arrow-rs and datafusion to match.
                    field_string.push_str("non-null ");
                }
                field_string.push_str(&type_info(objects, &field.typ));
            }
            field_string.push('\n');
            field_string.push('\n');
        }

        for line in field
            .docs
            .lines_for(reporter, objects, Target::WebDocsMarkdown)
        {
            field_string.push_str(&line);
            field_string.push('\n');
        }

        fields.push(field_string);
    }

    if !fields.is_empty() {
        let heading = match object.class {
            crate::ObjectClass::Struct => "## Fields",
            crate::ObjectClass::Enum(_) | crate::ObjectClass::Union => "## Variants",
        };
        putln!(o, "{heading}");
        for field in fields {
            putln!(o, "{field}");
        }
    }
}

fn write_used_by(o: &mut String, reporter: &Reporter, objects: &Objects, object: &Object) {
    let mut used_by = Vec::new();
    for ty in objects.values() {
        // Since blueprints are being skipped there used-by links should also be skipped
        if ty.scope() == Some("blueprint".to_owned()) {
            continue;
        }
        for field in &ty.fields {
            if field.typ.fqname() == Some(object.fqname.as_str()) {
                used_by.push(format!(
                    "* [`{}`](../{}/{}.md)",
                    ty.name,
                    ty.kind.plural_snake_case(),
                    ty.snake_case_name(),
                ));
            }
        }
    }
    used_by.sort();
    used_by.dedup(); // The same encoding can be used multiple times by the same component

    if used_by.is_empty() {
        // NOTE: there are some false positives here, because unions can only
        // reference other tables, but they are unwrapped in the codegen.
        // So for instance: `union Angle` uses `rerun.encodings.Float32` in
        // `angle.rs`, but in the generated code that encoding is unused.
        if false {
            reporter.warn(&object.virtpath, &object.fqname, "Unused object");
        }
    } else {
        putln!(o, "## Used by");
        putln!(o);
        for ty in used_by {
            putln!(o, "{ty}");
        }
    }
}

fn write_archetype_fields(
    objects: &Objects,
    page: &mut String,
    object: &Object,
    view_per_archetype: &ViewsPerArchetype,
) {
    if object.fields.is_empty() {
        return;
    }

    putln!(page, "## Fields");
    let grouped_by_kind: HashMap<FieldKind, Vec<&ObjectField>> =
        object.fields.iter().into_group_map_by(|field| {
            field
                .kind()
                .expect("All archetype fields must have a 'kind'")
        });

    for kind in FieldKind::ALL {
        let Some(fields) = grouped_by_kind.get(&kind) else {
            continue;
        };

        putln!(page, "### {kind}");

        for field in fields {
            let Some(fqname) = field.typ.fqname() else {
                panic!("Archetype field should be object: {:?}", field.name);
            };
            let Some(ty) = objects.get(fqname) else {
                panic!("Archetype field should be object: {:?}", field.name);
            };

            putln!(
                page,
                "* `{}`: [`{}`](../{}/{}.md)",
                field.name,
                ty.name,
                ty.kind.plural_snake_case(),
                ty.snake_case_name(),
            );
        }

        putln!(page);
    }

    putln!(page);
    putln!(page, "## Can be shown in");

    if let Some(view_types) = view_per_archetype.get(&object.fqname) {
        for ViewReference {
            view_name,
            explanation,
        } in view_types
        {
            write!(
                page,
                "* [{view_name}](../views/{}.md)",
                re_case::to_snake_case(view_name)
            )
            .ok();
            if let Some(explanation) = explanation {
                write!(page, " ({explanation})").ok();
            }
            putln!(page);
        }
    }

    for view in objects
        .objects_of_kind(ObjectKind::View)
        .filter(|view| view.is_attr_set(DocsAttr::ArchetypeAgnostic))
    {
        putln!(
            page,
            "* [{}](../views/{}.md)",
            view.name,
            view.snake_case_name()
        );
    }
}

fn write_visualized_archetypes(
    reporter: &Reporter,
    objects: &Objects,
    page: &mut String,
    view: &Object,
    views_per_archetype: &ViewsPerArchetype,
) {
    let mut archetype_fqnames = Vec::new();
    for (fqname, reference) in views_per_archetype {
        for ViewReference {
            view_name,
            explanation,
        } in reference
        {
            if view_name == &view.name {
                archetype_fqnames.push((fqname.clone(), explanation));
            }
        }
    }

    let is_archetype_agnostic = view.is_attr_set(DocsAttr::ArchetypeAgnostic);

    if view.is_attr_set(DocsAttr::NoData) {
        if !archetype_fqnames.is_empty() || is_archetype_agnostic {
            reporter.error(
                &view.virtpath,
                &view.fqname,
                "A `#[docs(no_data)]` view can't visualize archetypes.",
            );
        }
        return;
    }

    if archetype_fqnames.is_empty() && !is_archetype_agnostic {
        reporter.error(&view.virtpath, &view.fqname, "No archetypes use this view.");
        return;
    }

    // Put the archetypes in alphabetical order but put the ones with extra explanation last.
    archetype_fqnames.sort_by_key(|(fqname, explanation)| (explanation.is_some(), fqname.clone()));

    putln!(page, "## Visualized archetypes");
    putln!(page);

    if is_archetype_agnostic {
        putln!(page, "Any data can be displayed by the {}.", view.name);
    } else {
        for (fqname, explanation) in archetype_fqnames {
            let object = &objects[&fqname];
            write!(
                page,
                "* [`{}`](../{}/{}.md)",
                object.name,
                object.kind.plural_snake_case(),
                object.snake_case_name()
            )
            .ok();
            if let Some(explanation) = explanation {
                write!(page, " ({explanation})").ok();
            }
            putln!(page);
        }
    }
    putln!(page);
}

fn write_view_properties(reporter: &Reporter, objects: &Objects, page: &mut String, view: &Object) {
    if view.fields.is_empty() {
        return;
    }

    putln!(page, "## Properties");
    putln!(page);

    // Each field in a view should be a property
    for field in &view.fields {
        write_view_property(reporter, objects, page, field);
    }
}

fn write_view_property(
    reporter: &Reporter,
    objects: &Objects,
    o: &mut String,
    field: &ObjectField,
) {
    putln!(o, "### `{}`", field.name);

    let top_level_docs = field
        .docs
        .lines_for(reporter, objects, Target::WebDocsMarkdown);

    if top_level_docs.is_empty() {
        reporter.error(&field.virtpath, &field.fqname, "Undocumented view property");
    }

    for line in top_level_docs {
        putln!(o, "{line}");
    }

    // If there's more than one fields on this type, list them:
    let Some(field_fqname) = field.typ.fqname() else {
        return;
    };
    let object = &objects[field_fqname];

    let mut fields = Vec::new();
    for field in &object.fields {
        fields.push(format!(
            "* `{}`: {}",
            field.name,
            field
                .docs
                .first_line(reporter, objects, Target::WebDocsMarkdown)
                .unwrap_or_default()
        ));
    }

    if fields.len() > 1 {
        putln!(o);
        for field in fields {
            putln!(o, "{field}");
        }
    }

    // Note that we don't list links to reference docs for this type since this causes a lot of clutter.
}

fn write_example_list(o: &mut String, examples: &[ExampleInfo<'_>]) {
    if examples.is_empty() {
        return;
    }

    if examples.len() > 1 {
        putln!(o, "## Examples");
    } else {
        putln!(o, "## Example");
    }
    putln!(o);

    for ExampleInfo {
        path,
        name,
        title,
        image,
        alt,
        exclude_from_api_docs: _,
        missing_extensions: _,
    } in examples
    {
        let title = title.unwrap_or(name);
        putln!(o, "### {title}");
        putln!(o);
        putln!(o, "snippet: {path}");
        if let Some(image_url) = image {
            putln!(o);
            // Without a dedicated alt text, the example title is the best description we have.
            let alt = alt.unwrap_or(title);
            for line in image_url
                .image_stack()
                .snippet_id(SnippetId(path.as_str()))
                .alt(alt)
                .finish()
            {
                putln!(o, "{line}");
            }
        }
        putln!(o);
    }
}
