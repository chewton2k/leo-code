(source, colors, width) => {
  let svg;
  try {
    svg = pele.render(source, { links: false, images: false, autoDirection: false, fontSize: 14, measurer: { width } }).svg;
  } catch (error) {
    return String(error.code);
  }
  const known = new Map(Object.entries(JSON.parse(colors)));
  const declared = (style) => style.split(";").map((part) => [part.slice(0, part.indexOf(":")).trim(), part.slice(part.indexOf(":") + 1).trim()]).filter(([name]) => name);
  const tags = /<[a-zA-Z](?:[^">]|"[^"]*")*>/g;
  for (const tag of svg.match(tags)) {
    for (const [name, value] of declared(/ style="([^"]*)"/.exec(tag)?.[1] ?? "")) if (name.startsWith("--")) known.set(name, value);
  }
  const resolve = (value, depth = 0) => depth > 8 ? value : value.replace(/var\((--[\w-]+)(?:,\s*((?:[^()]|\([^()]*\))*))?\)/g, (_, name, fallback) => resolve(known.get(name) ?? fallback ?? "", depth + 1));
  const plain = (tag) => {
    const style = / style="([^"]*)"/.exec(tag);
    if (!style) return resolve(tag);
    let bare = tag.replace(style[0], "");
    let added = "";
    for (const [name, value] of new Map(declared(style[1]))) {
      if (name.startsWith("--")) continue;
      if (name === "stroke-dasharray" && value.split(/[\s,]+/).reduce((sum, part) => sum + parseFloat(part), 0) < 1) continue;
      bare = bare.replace(new RegExp(` ${name.replace(/[^\w-]/g, "")}="[^"]*"`), "");
      added += ` ${name}="${value.replace(/^(-?[\d.]+)px$/, "$1")}"`;
    }
    return resolve(bare.replace(/\/?>$/, (end) => added + end)).replace(/="(-?[\d.]+)px"/g, '="$1"');
  };
  const [, box, wide, tall] = /viewBox="([^"]*)" width="([^"]*)" height="([^"]*)"/.exec(svg);
  const root = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${box}" width="${wide}" height="${tall}" font-family="${known.get("--pele-font")}" font-size="14" fill="${known.get("--pele-fg")}">`;
  return root + svg.slice(svg.indexOf(">") + 1).replace(tags, plain);
}
