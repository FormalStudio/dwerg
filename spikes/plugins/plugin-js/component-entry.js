import {flush} from "./component.js";
import {__dispatch, __render, __settings, __view} from "dwerg";
import * as plugin from "./indicator.js";

const flatten = (node, nodes) => {
  const {children = [], ...rest} = node;
  nodes.push({...rest, children: children.length});
  for (const child of children) flatten(child, nodes);
  return nodes;
};

const render = () => flatten(JSON.parse(__render()), []);

export const start = settings => {
  __settings(settings);
  __view(plugin);
  flush();
  return render();
};

export const handle = ({tag, val}) => {
  __dispatch(JSON.stringify(tag === "reply" ? {type: tag, ...val} : {type: tag, id: val}));
  return render();
};
