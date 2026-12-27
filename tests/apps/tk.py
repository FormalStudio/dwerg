"""An editor of Tk with a menu. It says what is chosen."""

import tkinter

window = tkinter.Tk(className="tk")
window.title("ready")
window.geometry("420x260")
bar = tkinter.Menu(window)
menu = tkinter.Menu(bar, tearoff=False)
for name in ["first", "second", "a third one that is longer"]:
    menu.add_command(label=name, command=lambda name=name: print("chosen", name, flush=True))
bar.add_cascade(label="File", menu=menu)
window.config(menu=bar)
text = tkinter.Text(window)
text.pack(fill="both", expand=True)
# Its own key for this is that of Emacs.
text.bind("<Control-a>", lambda _: text.tag_add("sel", "1.0", "end-1c") or "break")
text.focus_set()
window.mainloop()
