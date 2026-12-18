class Widget
  def self.safe_initialization!
    extend SafeInit
  end

  def show
    track
  end
end

Engine.on_boot { Widget.include(Tracking) }
Widget.safe_initialization!
Widget.new
