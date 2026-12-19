class Note
  include Shown
end

class Memo < Note
  def visibility; "x"; end
end

module Shown
  extend ActiveSupport::Concern

  included do
    enum :visibility, { open: 0, closed: 1 }
  end

  def check
    self.visibility
  end
end
