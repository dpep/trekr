class Widget
  def run
    secret
    self.secret
    self.level = 1
    twin = Widget.new
    twin.secret
  end

  def level=(value); end

  private :level=

  def stash; end

  private

  def secret; end

  attr_reader :hidden
end

w = Widget.new
w.secret
w.hidden
w.send(:secret)
w.stash
w.public_send(:secret)

class Widget
  private def sealed; end
end
w.sealed
