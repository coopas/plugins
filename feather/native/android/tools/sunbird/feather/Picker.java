package tools.sunbird.feather;

import android.app.Activity;
import android.app.Application;
import android.app.Fragment;
import android.content.ContentResolver;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import android.webkit.MimeTypeMap;
import java.lang.reflect.Field;
import java.util.Map;

/**
 * Android's "open file" screen over Discord's activity. A fragment, since only
 * an activity's own code or its fragments hear what was picked.
 *
 * <p>Public with a public constructor, as fragments must be.
 */
public final class Picker extends Fragment implements Application.ActivityLifecycleCallbacks {
   /** Where an activity saves its fragments. */
   private static final String FRAGMENTS = "android:fragments";

   /** What {@link #poll} answers next, or null while the user picks. */
   private static String answer;

   /** Shows the screen. */
   public static void open() {
      answer(null);
      new Handler(Looper.getMainLooper())
            .post(
                  () -> {
                     try {
                        Activity activity = activity();
                        Picker picker = new Picker();
                        picker.setRetainInstance(true);
                        activity.getApplication().registerActivityLifecycleCallbacks(picker);
                        activity
                              .getFragmentManager()
                              .beginTransaction()
                              .add(picker, "feather")
                              .commitAllowingStateLoss();
                     } catch (Throwable thrown) {
                        answer("!" + thrown);
                     }
                  });
   }

   /**
    * Null while the user picks, empty when they backed out, {@code !why} when it
    * failed, else the open file as {@code descriptor/name}. The descriptor is the
    * caller's to close.
    */
   public static synchronized String poll() {
      String given = answer;
      answer = null;
      return given;
   }

   private static synchronized void answer(String given) {
      answer = given;
   }

   /** The activity in front. */
   private static Activity activity() throws ReflectiveOperationException {
      Class<?> threads = Class.forName("android.app.ActivityThread");
      Object thread = threads.getMethod("currentActivityThread").invoke(null);
      Activity behind = null;
      for (Object record : ((Map<?, ?>) field(thread, "mActivities")).values()) {
         Activity activity = (Activity) field(record, "activity");
         if (activity == null || activity.isFinishing()) {
            continue;
         }
         if (!(Boolean) field(record, "paused")) {
            return activity;
         }
         behind = activity;
      }
      if (behind == null) {
         throw new IllegalStateException("Discord has no screen open");
      }
      return behind;
   }

   private static Object field(Object of, String name) throws ReflectiveOperationException {
      Field field = of.getClass().getDeclaredField(name);
      field.setAccessible(true);
      return field.get(of);
   }

   @Override
   public void onCreate(Bundle state) {
      super.onCreate(state);
      Intent intent =
            new Intent(Intent.ACTION_GET_CONTENT)
                  .addCategory(Intent.CATEGORY_OPENABLE)
                  .setType("*/*");
      try {
         startActivityForResult(intent, 1);
      } catch (RuntimeException thrown) {
         answer("!" + thrown);
         leave();
      }
   }

   @Override
   public void onActivityResult(int request, int result, Intent data) {
      ContentResolver resolver = getActivity().getContentResolver();
      leave();
      Uri uri = result == Activity.RESULT_OK && data != null ? data.getData() : null;
      if (uri == null) {
         answer("");
         return;
      }
      // A file that is only in the cloud is downloaded as it opens.
      new Thread(() -> answer(read(resolver, uri)), "feather-open").start();
   }

   private static String read(ContentResolver resolver, Uri uri) {
      try {
         String name = name(resolver, uri);
         ParcelFileDescriptor file = resolver.openFileDescriptor(uri, "r");
         if (file == null) {
            return "!the app it is in gave no file";
         }
         return file.detachFd() + "/" + name;
      } catch (Exception thrown) {
         return "!" + thrown;
      }
   }

   private static String name(ContentResolver resolver, Uri uri) {
      String name = null;
      String[] columns = {OpenableColumns.DISPLAY_NAME};
      try (Cursor cursor = resolver.query(uri, columns, null, null, null)) {
         if (cursor != null && cursor.moveToFirst()) {
            name = cursor.getString(0);
         }
      }
      if (name == null || name.isEmpty()) {
         name = "file";
      }
      // Some apps leave out the extension, which tells feather what a file is.
      if (name.indexOf('.') < 0) {
         String extension =
               MimeTypeMap.getSingleton().getExtensionFromMimeType(resolver.getType(uri));
         if (extension != null) {
            name += "." + extension;
         }
      }
      return name;
   }

   private void leave() {
      getActivity().getApplication().unregisterActivityLifecycleCallbacks(this);
      getFragmentManager().beginTransaction().remove(this).commitAllowingStateLoss();
   }

   /**
    * Keeps this fragment out of what Android saves. Were Discord killed behind the
    * picker, its next start would look for this class in Discord's own code and
    * crash.
    */
   @Override
   public void onActivitySaveInstanceState(Activity activity, Bundle state) {
      if (activity == getActivity()) {
         state.remove(FRAGMENTS);
      }
   }

   @Override
   public void onActivityCreated(Activity activity, Bundle state) {}

   @Override
   public void onActivityStarted(Activity activity) {}

   @Override
   public void onActivityResumed(Activity activity) {}

   @Override
   public void onActivityPaused(Activity activity) {}

   @Override
   public void onActivityStopped(Activity activity) {}

   @Override
   public void onActivityDestroyed(Activity activity) {}
}
