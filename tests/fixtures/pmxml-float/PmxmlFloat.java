// Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
// version 2.1 or later.
//
// Prints MPXJ's slack values for the activities of PMXML files, as used for
// expected.tsv. See README.md.

import java.io.File;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;

import org.mpxj.Duration;
import org.mpxj.ProjectFile;
import org.mpxj.Task;
import org.mpxj.TimeUnit;
import org.mpxj.primavera.PrimaveraPMFileReader;

public class PmxmlFloat
{
   public static void main(String[] args) throws Exception
   {
      System.out.println("file\tactivity\tstart\tfinish\ttotal\tfree\tcritical");
      for (String arg : args)
      {
         File file = new File(arg);
         ProjectFile project;
         try
         {
            project = new PrimaveraPMFileReader().read(file);
         }
         catch (Exception ex)
         {
            System.out.println(file.getName() + "\tFAILED\t-\t-\t-\t-\t-");
            continue;
         }

         List<Task> tasks = new ArrayList<>(project.getTasks());
         tasks.removeIf(t -> t.getSummary());
         tasks.sort(Comparator.comparing(Task::getUniqueID));
         for (Task task : tasks)
         {
            System.out.println(file.getName() + "\t" + task.getUniqueID() + "\t" + text(task.getStartSlack()) + "\t" + text(task.getFinishSlack()) + "\t" + text(task.getTotalSlack()) + "\t" + text(task.getFreeSlack()) + "\t" + task.getCritical());
         }
      }
   }

   private static String text(Duration duration)
   {
      if (duration == null)
      {
         return "-";
      }
      if (duration.getUnits() != TimeUnit.HOURS)
      {
         throw new IllegalArgumentException(duration.toString());
      }
      return Double.toString(duration.getDuration());
   }
}
