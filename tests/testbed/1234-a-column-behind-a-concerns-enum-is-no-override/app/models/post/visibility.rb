module Post::Visibility
  extend ActiveSupport::Concern

  included do
    enum :visibility, { open: 0, closed: 1 }
  end

  def set_visibility
    self.visibility ||= :open
  end
end
