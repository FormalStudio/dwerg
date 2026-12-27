import javax.swing.JFrame;
import javax.swing.JMenu;
import javax.swing.JMenuBar;
import javax.swing.JTextArea;
import javax.swing.SwingUtilities;

/** An editor of Swing with a menu. It says what is chosen. */
public class Swing {
    public static void main(String[] arguments) {
        SwingUtilities.invokeLater(() -> {
            JFrame window = new JFrame("ready");
            JMenu menu = new JMenu("File");
            for (String name : new String[] {"first", "second", "a third one that is longer"}) {
                menu.add(name).addActionListener(event -> System.out.println("chosen " + name));
            }
            JMenuBar bar = new JMenuBar();
            bar.add(menu);
            window.setJMenuBar(bar);
            window.add(new JTextArea());
            window.setSize(420, 260);
            window.setDefaultCloseOperation(JFrame.EXIT_ON_CLOSE);
            window.setVisible(true);
        });
    }
}
