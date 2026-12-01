// @ts-check

import { Application, DeclarationReflection, DefaultTheme, Slugger } from "typedoc";

/** @param {DeclarationReflection} viewer */
function* currentTasks(viewer) {
  for (const group of viewer.groups ?? []) {
    const members = group.children.filter((child) => !child.isDeprecated());
    if (members.length > 0) {
      yield { group, members };
    }
  }
}

class ViewerReferenceTheme extends DefaultTheme {
  /** @param {import("typedoc").ProjectReflection} project */
  buildNavigation(project) {
    const viewer = project.getChildByName("WebViewer");
    if (!(viewer instanceof DeclarationReflection)) {
      return super.buildNavigation(project);
    }

    const slugger = new Slugger(this.application.options.getValue("sluggerConfiguration"));
    const tasks = [];
    for (const { group, members } of currentTasks(viewer)) {
      tasks.push({
        text: group.title,
        path: `${this.router.getFullUrl(viewer)}#${slugger.slug(group.title)}`,
        children: members.map((member) => ({
          text: member.name,
          kind: member.kind,
          path: this.router.getFullUrl(member),
        })),
      });
    }

    return [...tasks, { text: "Types and exports", children: super.buildNavigation(project) }];
  }
}

/** @param {Application} app */
export function load(app) {
  app.renderer.defineTheme("viewer-reference", ViewerReferenceTheme);

  app.on(Application.EVENT_VALIDATE_PROJECT, (project) => {
    const viewer = project.getChildByName("WebViewer");
    if (viewer instanceof DeclarationReflection) {
      const allowedGroups = app.options.getValue("groupOrder");
      const missing = new Set(allowedGroups);
      for (const { group, members } of currentTasks(viewer)) {
        if (!allowedGroups.includes(group.title)) {
          for (const member of members) {
            app.logger.error(
              `WebViewer.${member.name}: unexpected group "${group.title}". Set @group to a task in groupOrder.`,
            );
          }
          continue;
        }
        missing.delete(group.title);
        if (!group.description?.some((part) => part.text.trim())) {
          app.logger.error(`Add a nonempty @groupDescription for "${group.title}" on WebViewer.`);
        }
      }
      for (const title of missing) {
        app.logger.error(
          `No current WebViewer members in "${title}". Assign a member or remove it from groupOrder.`,
        );
      }
    }

    const allowed = app.options.getValue("categoryOrder");
    const fallback = app.options.getValue("defaultCategory");
    const categorized = new Set();

    const categories = project.categories ?? [];
    for (const title of allowed) {
      const category = categories.find((item) => item.title === title);
      if (!category) {
        app.logger.error(
          `No exports in category "${title}". Assign an export or remove it from categoryOrder.`,
        );
      } else if (!category.description?.some((part) => part.text.trim())) {
        app.logger.error(
          `Missing description for "${title}". Add a nonempty @categoryDescription in index.ts.`,
        );
      }
    }

    for (const category of categories) {
      if (category.title === fallback) {
        continue;
      }
      for (const child of category.children) {
        categorized.add(child);
        if (!allowed.includes(category.title)) {
          app.logger.error(
            `${child.name}: unknown @category "${category.title}". Use a category from categoryOrder in typedoc.json.`,
          );
        }
      }
    }

    for (const child of project.children ?? []) {
      if (!categorized.has(child)) {
        app.logger.error(`${child.name}: add a @category tag from categoryOrder in typedoc.json.`);
      }
    }
  });
}
