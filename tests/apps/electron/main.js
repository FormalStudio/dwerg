const { app, BrowserWindow, Menu } = require("electron");
const path = require("path");

app.whenReady().then(() => {
  const window = new BrowserWindow({ width: 700, height: 400 });
  const menu = Menu.buildFromTemplate(["cut", "copy", "paste", "selectAll"].map((role) => ({ role })));
  window.webContents.on("context-menu", () => menu.popup());
  window.loadFile(path.join(__dirname, "..", "page.html"));
});
