// Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
// version 2.1 or later.
//
// Prints the float MPXJ gives for the Reading Room files, or, after
// "schedule", compares the dates in one file with MPXJ's own P6 scheduler.
// See README.md.

import java.io.File;
import org.mpxj.Duration;
import org.mpxj.ProjectFile;
import org.mpxj.Task;
import org.mpxj.TimeUnit;
import org.mpxj.cpm.PrimaveraScheduler;
import org.mpxj.primavera.PrimaveraPMFileReader;
import org.mpxj.primavera.PrimaveraXERFileReader;

public class ReadingRoom
{
   static ProjectFile read(String file) throws Exception
   {
      return (file.endsWith(".xer") ? new PrimaveraXERFileReader() : new PrimaveraPMFileReader()).read(file);
   }

   static String hours(ProjectFile project, Duration d)
   {
      return d == null ? "-" : String.valueOf(d.convertUnits(TimeUnit.HOURS, project.getProjectProperties()).getDuration());
   }

   static String dates(Task t)
   {
      return t.getRemainingEarlyStart() + " " + t.getRemainingEarlyFinish() + " " + t.getRemainingLateStart() + " " + t.getRemainingLateFinish();
   }

   static void schedule(String file) throws Exception
   {
      ProjectFile written = read(file);
      ProjectFile scheduled = read(file);
      new PrimaveraScheduler().schedule(scheduled, scheduled.getProjectProperties().getPlannedStart());
      int same = 0;
      int different = 0;
      for (Task t : written.getTasks())
      {
         if (t.getSummary())
         {
            continue;
         }
         String theirs = dates(scheduled.getTaskByUniqueID(t.getUniqueID()));
         if (dates(t).equals(theirs))
         {
            ++same;
         }
         else
         {
            ++different;
            System.out.println(t.getActivityID() + "\n  file " + dates(t) + "\n  MPXJ " + theirs);
         }
      }
      System.out.println("same " + same + ", different " + different);
   }

   public static void main(String[] args) throws Exception
   {
      if (args[0].equals("schedule"))
      {
         schedule(args[1]);
         return;
      }
      System.out.println("file\tactivity\tstart\tfinish\ttotal\tfree\tcritical");
      for (String file : args)
      {
         ProjectFile project = read(file);
         for (Task t : project.getTasks())
         {
            if (!t.getSummary())
            {
               System.out.println(String.join("\t", new File(file).getName(), t.getActivityID(),
                  hours(project, t.getStartSlack()), hours(project, t.getFinishSlack()),
                  hours(project, t.getTotalSlack()), hours(project, t.getFreeSlack()),
                  String.valueOf(t.getCritical())));
            }
         }
      }
   }
}
