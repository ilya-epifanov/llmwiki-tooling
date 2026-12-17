# Glossary

**Page**: a Markdown file in a configured wiki directory. Its filename stem is its name.

**Alias**: another name a page answers to, listed in its frontmatter `aliases`.

**Internal link**: a link from one wiki file to a page, written in Obsidian style (`[[Page]]`) or Markdown style (`[text](Page.md)`), in the body or in a frontmatter value.

**Destination**: the part of an internal link that says where it points: the page name or path, plus an optional fragment. A reference-style link keeps its destination in the reference definition, shared by every use of the label.

**Retarget**: change which page or heading a link's destination points at, keeping its style, display text and fragment kind.

**Finding**: one problem a lint check reports about one file.
